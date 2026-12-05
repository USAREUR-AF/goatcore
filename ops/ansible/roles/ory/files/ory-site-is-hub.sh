#!/usr/bin/env bash
# ory-site-is-hub.sh <tool>: may a hub-only Ory write (class 5, inventory K7,
# K8, K13, K15) run at this site? Runs on the site's mgmt host and reads only
# the site's own record, in its kratos database: the Spock node this database
# is (goat_local_node) and the hub this site has recorded (goat_hub_name, the
# table goat_hub_site that ory-narrow-repset writes from goatnet_hub_site).
# Nothing the caller passes names the hub.
#
#   exit 0   the write may run: this site is the hub, or the database has no
#            Spock node (one site, nothing replicates)
#   exit 3   GB-562: the record names another site as the hub
#   exit 4   GB-563: Spock runs here and no hub is recorded
#   exit 5   GB-564: the record cannot be read
#
# The message on stderr names the code, the tool, this site's node and the
# hub. ORY_PG_CONTAINER names the Postgres container (default postgres-a, the
# mgmt-host compose service; ory-narrow-repset's ory_spock_postgres_container).
set -euo pipefail
tool="${1:?usage: ory-site-is-hub.sh <tool>}"
pg="${ORY_PG_CONTAINER:-postgres-a}"

read_one() { # read_one <sql>  -> the value in $got; exits 5 naming what failed
  if ! got=$(docker exec -u postgres "$pg" psql -U postgres -d kratos -v ON_ERROR_STOP=1 -tAqc "$1" 2>&1); then
    echo "GB-564: $tool refused: cannot read this site's hub record in the kratos database of container $pg: $(printf '%s' "$got" | tr '\n' ' ')" >&2
    exit 5
  fi
}

read_one "SELECT to_regclass('spock.local_node') IS NULL"
if [[ "$got" == t ]]; then
  echo "$tool: one site (no Spock in the kratos database of $pg): runs" >&2
  exit 0
fi
read_one "SELECT count(*) FROM spock.local_node"
if [[ "$got" == 0 ]]; then
  echo "$tool: one site (no Spock node in the kratos database of $pg): runs" >&2
  exit 0
fi
read_one "SELECT to_regprocedure('public.goat_hub_name()') IS NOT NULL AND to_regprocedure('public.goat_local_node()') IS NOT NULL"
if [[ "$got" != t ]]; then
  echo "GB-563: $tool refused: Spock runs in the kratos database of $pg and no hub is recorded there (the hub authority is not installed)" >&2
  exit 4
fi
read_one "SELECT coalesce(public.goat_local_node(), '')"; me="$got"
read_one "SELECT coalesce(public.goat_hub_name(), '')"; hub="$got"
if [[ -z "$hub" ]]; then
  echo "GB-563: $tool refused: Spock runs here (node $me) and goat_hub_site names no hub" >&2
  exit 4
fi
read_one "SELECT public.goat_node_is_site(public.goat_local_node(), public.goat_hub_name())"
if [[ "$got" != t ]]; then
  echo "GB-562: $tool refused: this site (node $me) is not the hub; the hub is $hub, and $tool runs only there" >&2
  exit 3
fi
echo "$tool: this site (node $me) is the hub ($hub): runs" >&2
exit 0
