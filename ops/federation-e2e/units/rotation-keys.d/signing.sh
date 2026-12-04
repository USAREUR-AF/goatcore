# shellcheck shell=bash
# A signing rotation (ADR 1289), read by units/rotation.sh (rot_load_key_steps).
#
# rot_rotate_args_signing: the rotating side's new seed. It is made here, kept in the lab's
# keys folder beside the side's seed, copied to the side's host as 0600, and named to the
# rotate command line: `rotate <partner> signing --new-seed <file>`.
#
# rot_partner_step_signing: the partner's step. Its phase 5 binds our new verifying key only
# with both values a call gives (--partner-key and --accept-partner-package, ADR 1289 D2),
# so both are passed, read from our side as on the call, and its phases to 14 run on the new
# package. The partner's keyring holding the new key is the check partner-keyring. Only once
# it passes does the lab take the new key as the side's own; the old one is kept beside it.

ROT_NEW_SEED=/etc/fed-e2e/signing-rotated.key

rot_rotate_args_signing() { # $1 rotating side, $2 partner
  local s="$1" kd h
  kd="$WORK/$s/keys"; h="$(drv_host "$s")"
  openssl genpkey -algorithm ed25519 -out "$kd/signing-rotated.pem" 2>/dev/null || return 1
  openssl pkey -in "$kd/signing-rotated.pem" -outform DER 2>/dev/null | tail -c 32 | od -An -tx1 | tr -d ' \n' > "$kd/signing-rotated.key"
  openssl pkey -in "$kd/signing-rotated.pem" -pubout -outform DER 2>/dev/null | tail -c 32 | base64 | tr -d '\n' > "$kd/signing-rotated.pub"
  chmod 0600 "$kd/signing-rotated.pem" "$kd/signing-rotated.key"
  [ "$(wc -c < "$kd/signing-rotated.key" | tr -d ' ')" = 64 ] || return 1
  docker cp -q "$kd/signing-rotated.key" "$h:$ROT_NEW_SEED" >&2 || return 1
  docker exec "$h" chmod 0600 "$ROT_NEW_SEED" >&2 || return 1
  printf -- '--new-seed %s\n' "$ROT_NEW_SEED"
}

rot_partner_step_signing() { # $1 rotating side, $2 partner, $3 first|second
  local s="$1" them="$2" kd pub d fp ad x f0="$FAILS"
  kd="$WORK/$s/keys"
  pub="$(cat "$kd/signing-rotated.pub" 2>/dev/null)" || rot_die "rotation: no new verifying key for $s at $kd/signing-rotated.pub"
  d="$(docker exec "$(drv_host "$s")" sha256sum "/var/lib/goat-federation/$them/ours.canonical.json" | cut -d' ' -f1)"
  fp="$(docker exec "$(drv_host "$s")" python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["identity"]["ca_fingerprint"])' "/var/lib/goat-federation/$them/ours.canonical.json")"
  ad="$(docker exec "$(drv_host "$them")" sha256sum "/var/lib/goat-federation/$s/agreement.json" | cut -d' ' -f1)"
  rec "rot-partner-step-signing-$s" -- bash -c "DRIVE_EXTRA='--accept-partner-package $d --partner-key $pub --partner-ca-fingerprint $fp --agreement-digest $ad' drive_x '$them' '$s' '$AVENUE' 5 14"
  rec "rot-partner-keyring-$s" -- bash -c \
    "k=\$(docker exec '$(drv_host "$them")' cat '/var/lib/goat-federation/$s/keys.txt' | grep '^$s=' | cut -d= -f2-)
     printf '%s in the keyring of %s: %s\nits new key: %s\n' '$s' '$them' \"\$k\" '$pub'
     [ \"\$k\" = '$pub' ]"
  [ "$FAILS" = "$f0" ] || return 0
  for x in pem key pub; do
    [ -f "$kd/signing.$x" ] && cp -p "$kd/signing.$x" "$kd/signing.previous.$x"
    [ -f "$kd/signing-rotated.$x" ] && cp -p "$kd/signing-rotated.$x" "$kd/signing.$x"
  done
  return 0
}
