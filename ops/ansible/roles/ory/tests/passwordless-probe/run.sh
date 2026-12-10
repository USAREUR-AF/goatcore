#!/usr/bin/env bash
# Passkeys as the first factor (ADR 1319 decision 11), probed on a Kratos image.
#
#   ops/ansible/roles/ory/tests/passwordless-probe/run.sh [<seconds to wait for a state change>]
#
# Starts the role's pinned Kratos image (ory_kratos_image in the role defaults,
# or KRATOS_IMAGE) on a throwaway Postgres, with passkeys as the first factor
# and passwords off, once with the identity schema's recovery address and once
# without it, runs probe.py beside each, then the role's own check
# files/ory-passkey-gaps.py. Needs docker and the postgres:16-alpine and
# python:3.12-slim images. Touches nothing outside its own network and containers.
# The database password is 14 bytes or more: the goat FIPS image refuses less.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
IMAGE="${KRATOS_IMAGE:-$(sed -n 's/^ory_kratos_image: *"\(.*\)"$/\1/p' "$HERE/../../defaults/main.yml")}"
WAIT="${1:-330}"
echo "image: $IMAGE"
tag=""
cleanup() {
  [ -n "$tag" ] || return 0
  docker rm -f "$tag" "$tag-pg" >/dev/null 2>&1 || true
  docker network rm "$tag" >/dev/null 2>&1 || true
}
trap cleanup EXIT
for variant in recovery-address no-recovery-address; do
  tag="ory-passwordless-probe-$variant-$$"
  docker network create "$tag" >/dev/null
  docker run -d --name "$tag-pg" --network "$tag" -e POSTGRES_PASSWORD=probe-password-0123 -e POSTGRES_DB=kratos postgres:16-alpine >/dev/null
  until docker exec "$tag-pg" pg_isready -U postgres -d kratos >/dev/null 2>&1; do sleep 1; done
  dsn="postgres://postgres:probe-password-0123@$tag-pg:5432/kratos?sslmode=disable"
  mounts=(-v "$HERE/kratos.yaml:/etc/config/kratos.yaml:ro" -v "$HERE/schema-$variant.json:/etc/config/schema.json:ro")
  docker run --rm --network "$tag" "${mounts[@]}" -e "DSN=$dsn" --entrypoint kratos "$IMAGE" \
    migrate sql -e --yes -c /etc/config/kratos.yaml >/dev/null
  docker run -d --name "$tag" --network "$tag" "${mounts[@]}" -e "DSN=$dsn" --entrypoint kratos "$IMAGE" \
    serve -c /etc/config/kratos.yaml >/dev/null
  echo "== schema with $variant"
  docker run --rm --network "container:$tag" -v "$HERE:/probe:ro" python:3.12-slim \
    python3 -I /probe/probe.py "$([ "$variant" = no-recovery-address ] && echo "$WAIT" || echo 0)" || true
  # The role's check before passwords go off: both probe identities lack a passkey.
  rc=0; docker run --rm --network "container:$tag" -v "$HERE/../../files:/files:ro" python:3.12-slim \
    python3 -I /files/ory-passkey-gaps.py >/dev/null || rc=$?
  echo "ory-passkey-gaps.py exit: $rc (1 = identities without a passwordless passkey listed)"
  cleanup
done
