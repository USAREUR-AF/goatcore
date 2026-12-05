# shellcheck shell=bash disable=SC2034  # sourced by run.sh; EXTRA is its array
# NetBird clients in the partition harness (gate row I2; inventory rule X15):
# NetBird management at a site, run at the fleet's pinned image against that
# site's database, and peers that enrol there and hold its Sync stream, so a
# scenario sees which network map serial each peer accepted. SQL shows
# accounts.network_serial; only a client shows whether a peer takes a map
# (the client ignores a map whose serial is below the one it holds).
#
# The peer is netbird-client/main.go: NetBird's own management client at the
# commit ops/netbird/Dockerfile builds management from, registering with a
# setup key and reading the Sync stream. It needs no TUN device, WireGuard
# interface or privilege, and runs in the harness's postgres-spock image.
#
# Opt-in: run.sh builds the peer (in the background, while the sites come up)
# only when a scenario it runs calls an nbc_ function, and starts management
# only when a scenario calls nbc_up or nbc_enrol. After each scenario
# nbc_down removes the scenario's management and peers. Every container is
# on $NET under $PFX; management's HTTP API is also on
# 127.0.0.1:$NBC_PORT_<site> (HARNESS_PORT_NBM_A, _B), for the hub
# directives applier. Peers publish nothing.
#
# Scenario API:
#   nbc_up [site ...]            in seed: the account's All group and an
#                                All-to-All accept policy at A (as an account
#                                is created with them), then management at
#                                each site named (default a b), ready for gRPC
#   nbc_key <site> <name>        a reusable setup key written at <site> as
#                                management stores it; prints the key itself
#   nbc_enrol <site> <name> <key>  a peer <name> registers with <site>'s
#                                management (started if not running) and holds
#                                its Sync stream; returns once registered
#   nbc_serial <name>            the network map serial <name> holds (0 before
#                                its first map)
#   nbc_peers <name>             the remote peer count of the map <name> holds
#   nbc_received <name>          maps <name> has received, accepted or not
#   nbc_ignored <name>           maps <name> ignored: serial below the one held
#   nbc_wait_serial <name> <min> [seconds]  until <name> holds a serial >= min
#                                (default 30 s); returns 1 at the timeout
#   nbc_mgmt_start <site>        start, or stop and start, <site>'s management;
#                                its peers reconnect on the client's own backoff
#   nbc_down                     every management and peer of this run
#
# Inputs: run.sh's WORK, PFX, NET, PW, IMAGE, NB_IMAGE, REPO and ACCT.

NBC_DIR="$WORK/nbc"
NBC_PORT_a="${HARNESS_PORT_NBM_A:-58090}"
NBC_PORT_b="${HARNESS_PORT_NBM_B:-58091}"
NBC_BUILT="$WORK/nbc.built"
NBC_ALL_GROUP="harness-nbc-all"
NBC_POLICY="harness-nbc-all-to-all"

nbc_build() { # in the background while the sites come up; writes $NBC_BUILT on success
  exec > "$WORK/nbc-build.log" 2>&1
  local df="$REPO/ops/netbird/Dockerfile" ref go_image
  # The commit and Go image management itself is built from.
  ref="$(awk -F'[= ]' '$1 == "ARG" && $2 == "NETBIRD_REF" { print $3; exit }' "$df")"
  go_image="$(awk '$1 == "FROM" && $3 == "AS" && $4 == "builder" { print $2; exit }' "$df")"
  [[ -n "$ref" && -n "$go_image" ]] || { echo "::error::no NETBIRD_REF or builder image in $df"; return 1; }
  echo "netbird $ref, $go_image"
  mkdir -p "$NBC_DIR"
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e CGO_ENABLED=0 -e GOFLAGS=-mod=mod \
    -v "$HERE/netbird-client/main.go:/helper.go:ro" -v "$WORK:/out" "$go_image" \
    sh -ec "mkdir /tmp/nb && cd /tmp/nb && git init -q . &&
            git fetch -q --depth 1 https://github.com/netbirdio/netbird.git $ref && git checkout -q FETCH_HEAD &&
            mkdir -p cmd/harness-nbc && grep -v '^//go:build ignore' /helper.go > cmd/harness-nbc/main.go &&
            go build -o /out/harness-nbc ./cmd/harness-nbc"
  : > "$NBC_BUILT"
}

nbc_ready_build() { # run.sh waits for the build with its other background steps, before any scenario
  [[ -f "$NBC_BUILT" ]] && return 0
  echo "nbc: the NetBird client did not build (or no scenario named an nbc_ function when the run started)" >&2
  tail -20 "$WORK/nbc-build.log" >&2 2>/dev/null
  return 1
}

nbc_mgmt_running() { [[ "$(docker inspect -f '{{.State.Running}}' "$PFX-nbm-$1" 2>/dev/null)" == true ]]; }

nbc_mgmt_start() { # nbc_mgmt_start <site>   management at the pinned image on <site>'s database, migrations skipped
  local s="$1" _ port="NBC_PORT_$1"
  docker rm -fv "$PFX-nbm-$s" >/dev/null 2>&1 || true
  ts_run_published "${!port}" docker run -d --name "$PFX-nbm-$s" --network "$NET" -p "127.0.0.1:${!port}:80" \
    -e NETBIRD_STORE_ENGINE=postgres -e NB_DISABLE_GEOLOCATION=true \
    -e NB_STORE_ENGINE_POSTGRES_DSN="host=$PFX-$s user=postgres password=$PW dbname=netbird port=5432 sslmode=disable" \
    -v "$WORK/management.json:/etc/netbird/management.json:ro" \
    "$NB_IMAGE" management --log-file console --disable-anonymous-metrics >/dev/null
  for _ in $(seq 1 60); do
    docker exec "$PFX-$s" bash -c "exec 3<>/dev/tcp/$PFX-nbm-$s/80" 2>/dev/null && return 0
    nbc_mgmt_running "$s" || break
    sleep 1
  done
  echo "nbc: management at site $s did not come up" >&2
  docker logs "$PFX-nbm-$s" 2>&1 | tail -20 >&2
  return 1
}

nbc_up() { # nbc_up [site ...]
  local s
  [[ $# -gt 0 ]] || set -- a b
  q a netbird "INSERT INTO groups (id, account_id, name, issued, resources)
               VALUES ('$NBC_ALL_GROUP', '$ACCT', 'All', 'api', '[]') ON CONFLICT (id) DO NOTHING;
               INSERT INTO policies (id, account_id, name, description, enabled, source_posture_checks)
               VALUES ('$NBC_POLICY', '$ACCT', 'Default', 'harness', true, '[]') ON CONFLICT (id) DO NOTHING;
               INSERT INTO policy_rules (id, policy_id, name, description, enabled, action, destinations, sources,
                                         bidirectional, protocol, ports, port_ranges)
               VALUES ('$NBC_POLICY', '$NBC_POLICY', 'Default', 'harness', true, 'accept', '[\"$NBC_ALL_GROUP\"]',
                       '[\"$NBC_ALL_GROUP\"]', true, 'all', '[]', '[]') ON CONFLICT (id) DO NOTHING;" >/dev/null
  for s in "$@"; do nbc_mgmt_running "$s" || nbc_mgmt_start "$s"; done
}

nbc_key() { # nbc_key <site> <name>  -> the setup key; management stores base64(sha256(upper(key)))
  local k
  k="$(openssl rand -hex 16 | tr '[:lower:]' '[:upper:]')"
  q "$1" netbird "INSERT INTO setup_keys (id, account_id, key, key_secret, name, type, created_at, expires_at, updated_at,
                                          revoked, used_times, auto_groups, usage_limit, ephemeral, allow_extra_dns_labels)
                  VALUES ('$(openssl rand -hex 10)', '$ACCT', encode(sha256(convert_to('$k', 'UTF8')), 'base64'),
                          '${k:0:5}****', '$2', 'reusable', now(), now() + interval '1 day', now(),
                          false, 0, '[]', 0, false, false);" >/dev/null
  echo "$k"
}

nbc_enrol() { # nbc_enrol <site> <name> <setup key>
  local s="$1" name="$2" _
  nbc_ready_build || return 1
  nbc_mgmt_running "$s" || nbc_mgmt_start "$s" || return 1
  mkdir -p "$NBC_DIR"
  rm -f "$NBC_DIR/$name.json"
  # USER and HOME: NetBird's dialer asks os/user who runs it, and with no
  # passwd entry for the harness user the static binary answers from these.
  docker run -d --name "$PFX-nbc-$name" --network "$NET" --user "$(id -u):$(id -g)" -e USER=harness -e HOME=/tmp \
    -v "$WORK/harness-nbc:/usr/local/bin/harness-nbc:ro" -v "$NBC_DIR:/state" \
    --entrypoint /usr/local/bin/harness-nbc "$IMAGE" "$PFX-nbm-$s:80" "$3" "$name" "/state/$name.json" >/dev/null
  for _ in $(seq 1 60); do
    [[ -s "$NBC_DIR/$name.json" ]] && return 0
    [[ "$(docker inspect -f '{{.State.Running}}' "$PFX-nbc-$name" 2>/dev/null)" == true ]] || break
    sleep 0.5
  done
  echo "nbc: $name did not register with site $s's management" >&2
  docker logs "$PFX-nbc-$name" 2>&1 | tail -10 >&2
  docker logs "$PFX-nbm-$s" 2>&1 | grep -iE 'error|warn' | tail -10 >&2
  return 1
}

nbc_field() { # nbc_field <name> <field>
  [[ -s "$NBC_DIR/$1.json" ]] || { echo "nbc: no peer $1" >&2; return 1; }
  jq -r ".$2" "$NBC_DIR/$1.json"
}
nbc_serial()   { nbc_field "$1" serial; }
nbc_peers()    { nbc_field "$1" peers; }
nbc_received() { nbc_field "$1" received; }
nbc_ignored()  { nbc_field "$1" ignored; }

nbc_wait_serial() { # nbc_wait_serial <name> <min> [seconds]
  local end=$(( $(date +%s) + ${3:-30} ))
  while (( $(date +%s) < end )); do
    (( $(nbc_serial "$1") >= $2 )) && return 0
    sleep 0.5
  done
  echo "nbc: $1 holds serial $(nbc_serial "$1"), not >= $2, after ${3:-30}s" >&2
  return 1
}

nbc_active() { [[ -n "$(docker ps -aq --filter "name=^$PFX-nb[cm]-")" ]]; }

nbc_down() { # management first, so a peer's disconnect writes nothing at its site
  local c
  for c in $(docker ps -aq --filter "name=^$PFX-nbm-"); do docker rm -fv "$c" >/dev/null; done
  for c in $(docker ps -aq --filter "name=^$PFX-nbc-"); do docker rm -fv "$c" >/dev/null; done
  rm -rf "$NBC_DIR"
}
