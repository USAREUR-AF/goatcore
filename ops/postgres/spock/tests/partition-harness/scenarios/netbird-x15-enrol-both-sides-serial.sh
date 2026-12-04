# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row N19. Rule X15: a counter on a shared row. accounts.network_serial is
# bumped by every enrolment and every group, policy, nameserver and peer
# change; setup_keys.used_times by every enrolment. Both sites increment from
# the same value and last-write-wins keeps one, so the serial can go backwards
# for the peers of the other site, and a one-off key can enrol a peer at each.
#
# Driven by: SQL, in the shape of NetBird's AddPeer (server/peer.go): one
# transaction of AddPeerToAccount, IncrementSetupKeyUsage and
# IncrementNetworkSerial (store/sql_store.go), from one one-off key
# (usage_limit 1) minted at A before the cut.
#   A, cut off: `netbird up --setup-key` enrols PA (serial N+1), then a peer
#     change (UpdatePeer: rename, serial N+2). A's peers hold N+2.
#   B, cut off, a second later: `netbird up --setup-key` with the same key
#     enrols PB (serial N+1). B's row is the later write, so last-write-wins
#     keeps B's N+1, below what A served.
# Pass beyond the common conditions (inventory §10 "Every peer receives a
# network map after heal"; rule X15), read in SQL:
#   - network_serial at each site equals the highest either site served, and
#     is not below what that site served;
#   - the key enrolled above its usage_limit is listed in the NetBird store's
#     value_collisions view, the resolution queue's input.
# That a peer's client then accepts the map it is sent is the network-map
# check a NetBird client in the harness adds; this file checks the store.

K=$(xid); PA=$(xid); PB=$(xid)
SERVED_A=""; SERVED_B=""
EXPECT="
b netbird resolution accounts update_update:keep_local 2
b netbird resolution setup_keys update_update:keep_local 1
"

serial() { nb "$1" "SELECT network_serial FROM accounts WHERE id = '$ACCT';"; }
enrol() { # enrol <site> <peer id> <name>   AddPeer with the one-off key K
  nb "$1" "BEGIN;
           INSERT INTO peers (id, account_id, key, name, dns_label, user_id, created_at, peer_status_connected,
                              peer_status_login_expired, peer_status_last_seen)
             VALUES ('$2', '$ACCT', encode(sha256(random()::text::bytea), 'base64'), '$3', '$3', '', now(), false, false, now());
           UPDATE setup_keys SET used_times = used_times + 1, last_used = now() WHERE id = '$K';
           UPDATE accounts SET network_serial = network_serial + 1 WHERE id = '$ACCT';
           COMMIT;"
}

seed() { nb_mint_key a "$K" "harness-x15-key-$RUN"; }
write_a() {
  enrol a "$PA" "harness-x15-pa-$RUN"
  nb a "BEGIN;
        UPDATE peers SET name = 'harness-x15-pa-renamed-$RUN' WHERE id = '$PA';
        UPDATE accounts SET network_serial = network_serial + 1 WHERE id = '$ACCT';
        COMMIT;"
  SERVED_A=$(serial a)
}
write_b() {
  sleep 1
  enrol b "$PB" "harness-x15-pb-$RUN"
  SERVED_B=$(serial b)
}

check() {
  local top=$(( SERVED_A > SERVED_B ? SERVED_A : SERVED_B )) s got served
  expect_eq "A served above B while cut off" "$(( SERVED_A > SERVED_B ))" 1
  for s in a b; do
    got=$(serial "$s")
    served=$SERVED_A; [[ "$s" == b ]] && served=$SERVED_B
    expect_eq "$s: network_serial is the highest either site served" "$got" "$top"
    expect_eq "$s: network_serial not below what $s served ($served)" "$(( got >= served ))" 1
    expect_eq "$s: both enrolled peers present" "$(nb "$s" "SELECT count(*) FROM peers WHERE id IN ('$PA','$PB');")" 2
    if [[ -z "$(nb "$s" "SELECT to_regclass('public.value_collisions');")" ]]; then
      fail "$s: the NetBird store has no value_collisions view"
    else
      expect_eq "$s: key enrolled above its usage_limit in value_collisions" \
        "$(nb "$s" "SELECT count(*) FROM value_collisions WHERE table_name = 'setup_keys' AND value = '$K';")" 1
    fi
  done
}
