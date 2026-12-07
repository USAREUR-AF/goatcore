#!/usr/bin/env bash
# spock-mesh-peering refuses (GB-622) a goatnet whose spock_mesh_databases
# names goat_admin while a site keeps the admin stores in their own databases
# (admin_stores_shared_database false or unset): ADR 1296 rollout step 5.
# Localhost only; each case writes an inventory of two sites, here and peer.
set -u
cd "$(dirname "$0")" || exit 1
export ANSIBLE_LOCALHOST_WARNING=False ANSIBLE_INVENTORY_UNPARSED_WARNING=False
fail=0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# case_ <name> <want 0|GB-622> <databases JSON> <here flag|unset> <peer flag|unset>
case_() {
  local inv="$tmp/$1.ini" rc h="" p=""
  [[ "$4" == unset ]] || h=" admin_stores_shared_database=$4"
  [[ "$5" == unset ]] || p=" admin_stores_shared_database=$5"
  printf '[sites]\nhere ansible_connection=local%s\npeer ansible_connection=local%s\n' "$h" "$p" > "$inv"
  ansible-playbook -i "$inv" playbook.yml -e "{\"spock_mesh_databases\": $3}" > "$tmp/$1.log" 2>&1
  rc=$?
  if { [[ "$2" == 0 ]] && [[ "$rc" == 0 ]]; } \
     || { [[ "$2" == GB-622 ]] && [[ "$rc" != 0 ]] && grep -q 'GB-622: spock_mesh_databases names goat_admin' "$tmp/$1.log"; }; then
    echo "  ok   $1 (rc $rc)"
  else
    echo "  FAIL $1 (rc $rc, want $2)"; sed -n '1,80p' "$tmp/$1.log"; fail=1
  fi
}
ADMIN='[{"name": "netbird"}, {"name": "goat_admin"}]'
NETBIRD='[{"name": "netbird"}]'
case_ every-site-on-goat-admin     0      "$ADMIN"   true  true
case_ peer-on-old-databases        GB-622 "$ADMIN"   true  false
case_ peer-flag-unset              GB-622 "$ADMIN"   true  unset
case_ here-on-old-databases        GB-622 "$ADMIN"   false true
case_ goat-admin-not-replicated    0      "$NETBIRD" true  false
case_ old-goatnet-not-replicated   0      "$NETBIRD" unset unset
# The message names the site on the old databases.
grep -q 'own databases (admin_stores_shared_database false or unset): peer\.' "$tmp/peer-on-old-databases.log" \
  || { echo "  FAIL the refusal does not name the peer"; fail=1; }
if [[ "$fail" == 0 ]]; then echo "spock-mesh-peering goat-admin-sites: PASS"; else echo "spock-mesh-peering goat-admin-sites: FAIL"; fi
exit "$fail"
