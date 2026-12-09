#!/usr/bin/env bash
# Spock peer DSNs carry no password: the replicator signs in from a libpq
# password file, SCRAM only (docs/design/spock-mesh-peering.md, "How the
# replicator signs in to a peer").
#
# Two postgres-spock sites replicate one table both ways with DSNs written the
# old way, password= in each. Then the shared tasks spock-mesh-peering and
# ory-narrow-repset include run against them with ansible-playbook, unchanged:
#   ops/ansible/tasks/spock-replicator-passfile.yml   write the file, prove it
#   ops/ansible/tasks/spock-dsn-passfile-heal.yml     rewrite stored DSNs, restart
# and the run checks:
#   1. no stored DSN at either site carries password=; each names the file and
#      require_auth=scram-sha-256; a second pass changes nothing
#   2. both subscriptions replicate again on the new DSN, rows flow both ways,
#      and a new subscription with initial data sync works from the file
#   3. a provider that asks for a cleartext password is refused, and the
#      password is in neither site's log nor the decoy's, over each container's
#      whole life: the fixture writes it without logging (q_unlogged), the
#      check reads each log to a file, prints any line that holds it and fails,
#      and a control container whose log does hold it proves the check sees it
#   4. the passfile tasks stop the play, before any DSN changes, when the file's
#      password does not sign in and when the container lacks the mount
#   6. spock-drift-watch signs in to both sites from the same file, SCRAM only:
#      the compare runs; the decoy is refused before any password is sent; a
#      libpq that does not know require_auth stops the script before it connects
#      unless this site's Postgres container is named, whose psql it then runs
#
#   IMAGE   postgres-spock image built from ops/postgres/spock (required)
#   KEEP=1  leave the containers up
#
# Needs docker, ansible-playbook and passwordless sudo (the tasks write the file
# as the container's postgres uid). Substrate: Linux Docker (CI).
set -euo pipefail

: "${IMAGE:?set IMAGE to a postgres-spock image}"
ROOT="$(cd "$(dirname "$0")/../../../../.." && pwd)"
PFX="dsnpf$$"; NET="$PFX-net"
# ':' and '\' exercise the password file's escaping.
PW='fixture:pw\only'
CQ="${PW//\\/\\\\}"            # the same, quoted for a conninfo value
DIR="$(mktemp -d)"; chmod 0755 "$DIR"
SPOCK_DIR="$DIR/spock"; PASSFILE="$SPOCK_DIR/replicator.pgpass"
WORK="$(mktemp -d)"

q() { docker exec "$PFX-$1" psql -U postgres -d "$2" -v ON_ERROR_STOP=1 -tAXq -c "$3"; }
# q_unlogged <site> <db> <sql>: as q, in a session that logs no statement. The
# image logs DDL and any statement over a second (conf/postgresql.conf), so a
# fixture statement that holds the password goes through here. psql sends each
# line of its input as its own statement, so the SETs act before the last one.
q_unlogged() {
  printf '%s\n' "SET log_statement = 'none';" "SET log_min_duration_statement = -1;" \
    "SET log_min_error_statement = 'panic';" "$3" |
    docker exec -i "$PFX-$1" psql -U postgres -d "$2" -v ON_ERROR_STOP=1 -tAXq -f -
}
# password_lines <container>: writes to $WORK/<container>.hits each line of the
# container's whole log that holds the password, plain or conninfo-quoted, shown
# as <password> and <password-quoted>; returns 1 if the log cannot be read. The
# log is read to a file first (a pipe into grep -q can close before docker logs
# ends, and under pipefail that hides the match) and deleted once searched.
password_lines() {
  local log="$WORK/$1.log" hits="$WORK/$1.hits" rc=0 l
  : >"$hits"
  docker logs "$1" >"$log" 2>&1 || { rm -f "$log"; return 1; }
  grep -F -e "$PW" -e "$CQ" -- "$log" >"$log.m" || rc=$?
  rm -f "$log"
  (( rc <= 1 )) || { rm -f "$log.m"; return 1; }
  while IFS= read -r l; do
    l="${l//"$CQ"/<password-quoted>}"
    printf '%s: %s\n' "$1" "${l//"$PW"/<password>}"
  done <"$log.m" >"$hits"
  rm -f "$log.m"
}
fail() { echo "::error::$*"; exit 1; }
cleanup() {
  [[ "${KEEP:-}" == 1 ]] && { echo "KEEP=1: containers $PFX-*, folders $DIR and $WORK (no log copies)"; return; }
  docker rm -fv "$PFX-a" "$PFX-b" "$PFX-decoy" "$PFX-nomount" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
  sudo rm -rf "$DIR"; rm -rf "$WORK"
}
trap cleanup EXIT

wait_ready() {
  for _ in $(seq 1 90); do
    docker exec "$1" pg_isready -h 127.0.0.1 -p 5432 -U postgres >/dev/null 2>&1 && { sleep 1; return 0; }
    sleep 1
  done
  docker logs "$1" 2>&1 | tail -30; fail "$1 never accepted a TCP connection"
}
start() { # start <name> [extra docker run args...]
  local n="$1"; shift
  docker run -d --name "$n" --network "$NET" -e POSTGRES_PASSWORD="$PW" "$@" "$IMAGE" \
    postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
}
wait_replicating() { # wait_replicating <site> <db>
  local st=""
  for _ in $(seq 1 60); do
    st="$(q "$1" "$2" "SELECT string_agg(status, ',') FROM spock.sub_show_status();")"
    [[ "$st" =~ ^(replicating,?)+$ ]] && return 0
    sleep 1
  done
  fail "$1/$2 subscriptions are '$st'"
}
expect_rows() { # expect_rows <site> <db> <n>
  local got=""
  for _ in $(seq 1 30); do
    got="$(q "$1" "$2" "SELECT count(*) FROM public.t;")"
    [[ "$got" == "$3" ]] && return 0
    sleep 1
  done
  fail "$1/$2 holds $got rows, want $3"
}

play() { # play <tasks yaml>  -> runs it against localhost with sudo; status of ansible-playbook
  printf '%s\n' "- hosts: localhost" "  gather_facts: false" "  become: true" \
    "  vars:" "    role_path: $ROOT/ops/ansible/roles/spock-mesh-peering" "  tasks:" > "$WORK/play.yml"
  printf '%s\n' "$1" >> "$WORK/play.yml"
  ANSIBLE_NOCOLOR=1 ANSIBLE_RETRY_FILES_ENABLED=0 ANSIBLE_LOCALHOST_WARNING=0 \
    ansible-playbook -i localhost, -c local "$WORK/play.yml" > "$WORK/play.out" 2>&1
}
passfile_tasks() { # passfile_tasks <container>
  cat <<EOF
    - ansible.builtin.include_tasks: $ROOT/ops/ansible/tasks/spock-replicator-passfile.yml
      vars: {srp_host: localhost, srp_container: "$1", srp_user: replicator, srp_password: "{{ lookup('env', 'DSNPF_PW') }}", srp_path: "$PASSFILE"}
EOF
}
heal_tasks() { # heal_tasks <container> <db>
  cat <<EOF
    - ansible.builtin.include_tasks: $ROOT/ops/ansible/tasks/spock-dsn-passfile-heal.yml
      vars: {sdh_container: "$1", sdh_database: "$2", sdh_passfile: "$PASSFILE"}
EOF
}
export DSNPF_PW="$PW"

docker network create "$NET" >/dev/null
mkdir -p "$SPOCK_DIR"
for s in a b; do start "$PFX-$s" -v "$SPOCK_DIR:$SPOCK_DIR:ro"; done
for s in a b; do wait_ready "$PFX-$s"; done
for s in a b; do
  q_unlogged "$s" postgres "CREATE ROLE replicator WITH LOGIN REPLICATION SUPERUSER PASSWORD \$pw\$${PW}\$pw\$;"
  for db in d e; do
    q "$s" postgres "CREATE DATABASE $db;"
    q "$s" "$db" "CREATE EXTENSION IF NOT EXISTS spock; CREATE TABLE public.t (id int PRIMARY KEY);"
  done
done

echo "== DSNs written the old way, password= in each =="
for s in a b; do
  q_unlogged "$s" d "SELECT spock.node_create('n_$s', 'host=$PFX-$s port=5432 dbname=d user=replicator password=''$CQ''');" >/dev/null
  q "$s" d "SELECT spock.repset_add_table('default', 'public.t');" >/dev/null
done
for pair in "a b" "b a"; do
  read -r sub prov <<<"$pair"
  q_unlogged "$sub" d "SELECT spock.sub_create(subscription_name := 'sub_${prov}_${sub}', provider_dsn := 'host=$PFX-$prov port=5432 dbname=d user=replicator password=''$CQ''', replication_sets := ARRAY['default'], synchronize_structure := false, synchronize_data := false, forward_origins := ARRAY[]::text[]);" >/dev/null
done
wait_replicating a d; wait_replicating b d
q a d "INSERT INTO public.t VALUES (1);"; expect_rows b d 1
[[ "$(q a d "SELECT count(*) FROM spock.node_interface WHERE if_dsn LIKE '%password=%';")" == 2 ]] \
  || fail "the fixture should start with two DSNs holding password= at site a"

echo "== 4a. a password file that does not sign in stops the play before any DSN changes =="
if DSNPF_PW="not-the-password" play "$(passfile_tasks "$PFX-a"; heal_tasks "$PFX-a" d)"; then
  fail "the play went on with a password file that does not sign in"
fi
grep -q "refuse to change any DSN while $PFX-a cannot use $PASSFILE" "$WORK/play.out" \
  || fail "the play did not stop at the passfile check: $(tail -20 "$WORK/play.out")"
grep -q 'No DSN was changed' "$WORK/play.out" || fail "the refusal does not say no DSN changed"
[[ "$(q a d "SELECT count(*) FROM spock.node_interface WHERE if_dsn LIKE '%password=%';")" == 2 ]] \
  || fail "a DSN changed although the passfile check failed"
if grep -qF "$PW" "$WORK/play.out"; then fail "the password appears in ansible output"; fi
echo "  stopped at the check; DSNs unchanged; password not in the output"

echo "== 4b. a container without the mount stops the play =="
start "$PFX-nomount"; wait_ready "$PFX-nomount"
# Made with q, so the image logs both statements (DDL): this container's log is
# the control for the step 3 check below, once with the password as written and
# once conninfo-quoted, as a DSN carries it.
q nomount postgres "CREATE ROLE replicator WITH LOGIN PASSWORD \$pw\$${PW}\$pw\$;"
q nomount postgres "COMMENT ON ROLE replicator IS 'host=$PFX-nomount user=replicator password=$CQ';"
if play "$(passfile_tasks "$PFX-nomount")"; then fail "the play went on in a container without the mount"; fi
grep -q 'predates the' "$WORK/play.out" || fail "the refusal does not name the missing mount: $(tail -20 "$WORK/play.out")"
password_lines "$PFX-nomount" || fail "control: could not read $PFX-nomount's log"
grep -qF '<password>' "$WORK/$PFX-nomount.hits" \
  || fail "control: the password the image logged is not found in $PFX-nomount's log, so the log check sees nothing"
grep -qF '<password-quoted>' "$WORK/$PFX-nomount.hits" \
  || fail "control: the conninfo-quoted password the image logged is not found in $PFX-nomount's log"
docker rm -fv "$PFX-nomount" >/dev/null
echo "  stopped, naming the mount"

echo "== 1-2. the shared tasks rewrite and restart =="
pids_before="$(q a d "SELECT string_agg(pid::text, ',' ORDER BY pid) FROM pg_stat_activity WHERE backend_type LIKE 'spock apply%';")"
play "$(passfile_tasks "$PFX-a"; passfile_tasks "$PFX-b"; heal_tasks "$PFX-a" d; heal_tasks "$PFX-b" d)" \
  || fail "the shared tasks failed: $(tail -30 "$WORK/play.out")"
[[ "$(sudo stat -c '%a %u' "$PASSFILE")" == "600 $(docker exec -u postgres "$PFX-a" id -u)" ]] \
  || fail "password file mode/owner is $(sudo stat -c '%a %u' "$PASSFILE")"
for s in a b; do
  [[ "$(q "$s" d "SELECT count(*) FROM spock.node_interface WHERE if_dsn ~ '(^|\s)password=';")" == 0 ]] \
    || fail "$s still stores a DSN with password="
  [[ "$(q "$s" d "SELECT count(*) FROM spock.node_interface WHERE if_dsn !~ ' passfile=$PASSFILE( |$)' OR if_dsn !~ ' require_auth=scram-sha-256( |$)';")" == 0 ]] \
    || fail "$s stores a DSN without the passfile or require_auth: $(q "$s" d 'SELECT if_dsn FROM spock.node_interface;')"
  if q "$s" d "SELECT if_dsn FROM spock.node_interface;" | grep -qF 'only'; then fail "$s DSN keeps a piece of the password"; fi
done
wait_replicating a d; wait_replicating b d
pids_after="$(q a d "SELECT string_agg(pid::text, ',' ORDER BY pid) FROM pg_stat_activity WHERE backend_type LIKE 'spock apply%';")"
[[ "$pids_before" != "$pids_after" ]] || fail "site a's apply worker was not restarted ($pids_before)"
q a d "INSERT INTO public.t VALUES (2);"; expect_rows b d 2
q b d "INSERT INTO public.t VALUES (3);"; expect_rows a d 3
echo "  no password= at either site; workers restarted ($pids_before -> $pids_after); rows flow both ways"

play "$(heal_tasks "$PFX-a" d; heal_tasks "$PFX-b" d)" || fail "second pass failed: $(tail -20 "$WORK/play.out")"
grep -q 'changed=0' "$WORK/play.out" || fail "a second pass changed something: $(grep -A2 'PLAY RECAP' "$WORK/play.out")"
echo "  a second pass changes nothing"

for s in a b; do
  q "$s" e "SELECT spock.node_create('n_$s', 'host=$PFX-$s port=5432 dbname=e user=replicator passfile=$PASSFILE require_auth=scram-sha-256');" >/dev/null
  q "$s" e "SELECT spock.repset_add_table('default', 'public.t');" >/dev/null
done
q b e "INSERT INTO public.t VALUES (7), (8);"
q a e "SELECT spock.sub_create(subscription_name := 'sub_b_a', provider_dsn := 'host=$PFX-b port=5432 dbname=e user=replicator passfile=$PASSFILE require_auth=scram-sha-256',
    replication_sets := ARRAY['default'], synchronize_structure := false, synchronize_data := true, forward_origins := ARRAY[]::text[]);" >/dev/null
wait_replicating a e; expect_rows a e 2
echo "  a new subscription with initial data sync works from the file"

echo "== 5. the live check (ops/scripts/spock-dsn-verify.sh) passes here, and fails on a password in a DSN =="
for s in a b; do
  SPOCK_PASSFILE="$PASSFILE" "$ROOT/ops/scripts/spock-dsn-verify.sh" "$PFX-$s" >"$WORK/verify.out" 2>&1 \
    || { cat "$WORK/verify.out"; fail "spock-dsn-verify.sh failed on $PFX-$s"; }
done
q a d "UPDATE spock.node_interface SET if_dsn = if_dsn || ' password=x' WHERE if_id = (SELECT min(if_id) FROM spock.node_interface);"
if SPOCK_PASSFILE="$PASSFILE" "$ROOT/ops/scripts/spock-dsn-verify.sh" "$PFX-a" >"$WORK/verify.out" 2>&1; then
  fail "spock-dsn-verify.sh passed with a password in a DSN"
fi
grep -q 'd: DSNs with a password: 1' "$WORK/verify.out" || { cat "$WORK/verify.out"; fail "the check failed for another reason"; }
q a d "UPDATE spock.node_interface SET if_dsn = regexp_replace(if_dsn, ' password=x$', '');"
echo "  passes on both sites; fails when a DSN carries a password"

echo "== 3. a provider that asks for a cleartext password is refused =="
start "$PFX-decoy"; wait_ready "$PFX-decoy"
q decoy postgres "SET password_encryption = 'md5'; CREATE ROLE replicator LOGIN SUPERUSER PASSWORD 'decoy';"
q decoy postgres "CREATE DATABASE d;"
docker exec --user root "$PFX-decoy" sed -i '1i host all replicator 0.0.0.0/0 password' /etc/postgresql/pg_hba.conf
q decoy postgres "SELECT pg_reload_conf();" >/dev/null
q decoy d "CREATE EXTENSION spock;"
q decoy d "SELECT spock.node_create('decoy', 'host=$PFX-decoy dbname=d user=replicator password=decoy');" >/dev/null
if out="$(q a d "SELECT spock.sub_create(subscription_name := 'sub_decoy_a', provider_dsn := 'host=$PFX-decoy port=5432 dbname=d user=replicator passfile=$PASSFILE require_auth=scram-sha-256',
    replication_sets := ARRAY['default'], synchronize_structure := false, synchronize_data := false, forward_origins := ARRAY[]::text[]);" 2>&1)"; then
  fail "a subscription to a cleartext-password provider was created"
fi
grep -q 'authentication method requirement "scram-sha-256" failed' <<<"$out" || fail "refused for another reason: $out"
leaks=""
for c in a b decoy; do
  password_lines "$PFX-$c" || fail "could not read $PFX-$c's log"
  [[ ! -s "$WORK/$PFX-$c.hits" ]] || leaks+="$(cat "$WORK/$PFX-$c.hits")"$'\n'
done
[[ -z "$leaks" ]] || { printf '%s' "$leaks"; fail "the password is in a container log (lines above)"; }
echo "  refused by require_auth; the password is in no log"

echo "== 6. spock-drift-watch signs in from the same file, SCRAM only =="
# drift-watch runs psql on the host, as root; here a stand-in runs site a's
# psql (libpq 16), where the file sits at the same path, and the script runs
# under sudo so it can read the file as root does on a site.
DW="$ROOT/ops/ansible/roles/spock-drift-watch/files/spock-drift-watch.sh"
mkdir -p "$WORK/bin"
printf '#!/usr/bin/env bash\nexec docker exec -i -e PGPASSWORD -e PGOPTIONS %s psql "$@"\n' "$PFX-a" >"$WORK/bin/psql"
chmod 0755 "$WORK/bin/psql"
drift_env() { # drift_env <peer> <peer>  -> env file comparing d.public.t on the two
  local peers="[" n
  for n in "$@"; do
    peers+="{\"name\":\"$n\",\"host\":\"$PFX-$n\",\"port\":5432,\"dbname\":\"d\",\"user\":\"replicator\",\"passfile\":\"$PASSFILE\"},"
  done
  printf 'SPOCK_DRIFT_SITE=t\nSPOCK_DRIFT_TEXTFILE=%q\nSPOCK_DRIFT_PEERS=%q\nSPOCK_DRIFT_TABLES=%q\n' \
    "$WORK/drift.prom" "${peers%,}]" '[{"db":"d","table":"t"}]' >"$WORK/drift.env"
  # DW_CONTAINER set: the Postgres container whose psql runs when the host's is too old.
  [[ -z "${DW_CONTAINER:-}" ]] || printf 'SPOCK_DRIFT_PSQL_CONTAINER=%q\n' "$DW_CONTAINER" >>"$WORK/drift.env"
}
run_drift() { # run_drift [PATH dir]  -> status of the script
  # shellcheck disable=SC2024 # the output file belongs to the runner, not root
  sudo env PATH="${1:-$WORK/bin}:$PATH" SPOCK_DRIFT_ENV_FILE="$WORK/drift.env" bash "$DW" >"$WORK/drift.out" 2>&1
}
drift_env a b
sudo rm -f "$WORK/drift.prom"
run_drift || { cat "$WORK/drift.out"; fail "drift-watch did not complete against a and b"; }
grep -q 'table_pair="a-vs-b/t"[^ ]* 0$' "$WORK/drift.prom" \
  || { cat "$WORK/drift.prom"; fail "drift-watch made no clean compare of a and b"; }
echo "  compares a and b, signed in from the file"

refused_before=$(docker logs "$PFX-decoy" 2>&1 | grep -c 'password authentication failed for user "replicator"' || true)
drift_env a decoy
run_drift && fail "drift-watch completed against the cleartext decoy"
refused_after=$(docker logs "$PFX-decoy" 2>&1 | grep -c 'password authentication failed for user "replicator"' || true)
[[ "$refused_after" == "$refused_before" ]] || fail "drift-watch sent a password to the cleartext decoy"
# The same sign-in without require_auth does send it: the check above can see it.
docker exec "$PFX-a" psql -X -w -d "host=$PFX-decoy dbname=d user=replicator passfile=$PASSFILE" -c '' >/dev/null 2>&1 || true
[[ "$(docker logs "$PFX-decoy" 2>&1 | grep -c 'password authentication failed for user "replicator"' || true)" -gt "$refused_after" ]] \
  || fail "control: a sign-in without require_auth left no trace at the decoy, so the check above proves nothing"
echo "  refuses the decoy before sending the password (a sign-in without require_auth sends it)"

mkdir -p "$WORK/oldbin"
printf '#!/usr/bin/env bash\necho %q >&2\nexit 1\n' 'psql: error: invalid connection option "require_auth"' >"$WORK/oldbin/psql"
chmod 0755 "$WORK/oldbin/psql"
drift_env a b
run_drift "$WORK/oldbin" && fail "drift-watch ran with a libpq that does not know require_auth"
grep -q 'does not know require_auth' "$WORK/drift.out" || { cat "$WORK/drift.out"; fail "drift-watch stopped for another reason"; }
echo "  stops on a libpq without require_auth"

# The same old host libpq, with this site's Postgres container named: the
# script runs that container's psql (libpq 16) and compares a and b.
DW_CONTAINER="$PFX-a" drift_env a b
sudo rm -f "$WORK/drift.prom"
run_drift "$WORK/oldbin" || { cat "$WORK/drift.out"; fail "drift-watch did not complete through the container's psql"; }
grep -q "running psql in container $PFX-a" "$WORK/drift.out" || { cat "$WORK/drift.out"; fail "drift-watch did not say it used the container"; }
grep -q 'table_pair="a-vs-b/t"[^ ]* 0$' "$WORK/drift.prom" \
  || { cat "$WORK/drift.prom"; fail "drift-watch made no clean compare of a and b through the container"; }
# A named container that is not there: it stops as before.
DW_CONTAINER="$PFX-absent" drift_env a b
run_drift "$WORK/oldbin" && fail "drift-watch ran with an old libpq and no container psql"
grep -q 'does not know require_auth' "$WORK/drift.out" || { cat "$WORK/drift.out"; fail "drift-watch stopped for another reason"; }
echo "  with an old host libpq, compares a and b through the container's psql; stops when the container is absent"

echo "PASS: dsn-passfile"
