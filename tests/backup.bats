#!/usr/bin/env bats
# ops/backup.sh ends non-zero and says the snapshot is local only when the
# 1Password copy was not made: `op` missing, `op` signed out with no service
# account token, or `op document create` failing. On a failed upload it does
# not print "Backup complete" or restore steps that name the 1Password item.
# A successful upload keeps "Backup complete" and exit 0.
#
# Every external command is stubbed: ssh answers for the remote host, scp
# materialises the snapshot copy, and op follows OP_STUB_MODE. Nothing here
# contacts a host, 1Password, or the network.

REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"

setup() {
  command -v tar >/dev/null || skip "tar not installed"
  FIXTURE="$BATS_TEST_TMPDIR/repo"
  BIN="$BATS_TEST_TMPDIR/bin"
  mkdir -p "$FIXTURE/ops/scripts/lib" "$BIN"
  cp "$REPO_ROOT/ops/backup.sh" "$FIXTURE/ops/backup.sh"
  cp "$REPO_ROOT/ops/scripts/lib/env-aliases.sh" "$FIXTURE/ops/scripts/lib/env-aliases.sh"

  # ssh: the last argument is the remote command. `hostname` answers testhost
  # so the snapshot name is stable; every other command succeeds silently.
  cat > "$BIN/ssh" <<'SH'
#!/usr/bin/env bash
for last; do :; done
if [ "$last" = "hostname" ]; then echo testhost; fi
exit 0
SH

  # scp: the last argument is the local destination. A real copy of the remote
  # snapshot directory would create it; the stub does the same with one file.
  cat > "$BIN/scp" <<'SH'
#!/usr/bin/env bash
for last; do :; done
mkdir -p "$last" || exit 1
printf 'x\n' > "$last/netbird.tar.gz"
exit 0
SH

  # op: signedout refuses `account get`; uploadfails accepts `account get` and
  # refuses `document create`; anything else succeeds at everything.
  cat > "$BIN/op" <<'SH'
#!/usr/bin/env bash
case "${OP_STUB_MODE:-ok}" in
  signedout)
    if [ "$1" = "account" ]; then exit 1; fi
    exit 0 ;;
  uploadfails)
    if [ "$1" = "document" ]; then exit 1; fi
    exit 0 ;;
  *)
    exit 0 ;;
esac
SH

  chmod +x "$BIN/ssh" "$BIN/scp" "$BIN/op"
}

# Run the fixture with a controlled PATH so the real machine's ssh, scp and op
# cannot leak into the test. OP_SERVICE_ACCOUNT_TOKEN is empty, which the
# script reads as unset. The interpreter is the suite's bash under test.
run_backup() {
  run env PATH="$BIN:/usr/bin:/bin" \
    NETHOST_HOST=nethost.example.org NETHOST_USER=operator NETBIRD_DOMAIN=example.org \
    OP_SERVICE_ACCOUNT_TOKEN= OP_STUB_MODE="$1" \
    "${BASH_UNDER_TEST:-/bin/bash}" "$FIXTURE/ops/backup.sh"
}

@test "backup: op not installed exits 2 and says the snapshot is local only" {
  rm "$BIN/op"
  # A real op in the system directories would be found instead of exercising
  # the missing-CLI branch — and a signed-in one could upload to a real vault.
  if (PATH="/usr/bin:/bin"; command -v op) >/dev/null 2>&1; then
    skip "op is installed on this machine; the missing-CLI case cannot be exercised"
  fi
  run_backup missing
  [ "$status" -eq 2 ]
  [[ "$output" == *"Local snapshot only"* ]]
  [[ "$output" != *"Backup complete"* ]]
}

@test "backup: signed-out op without a token exits 3 and names no 1Password item" {
  run_backup signedout
  [ "$status" -eq 3 ]
  [[ "$output" == *"Local snapshot only"* ]]
  [[ "$output" != *"Backup complete"* ]]
  [[ "$output" != *"op document get"* ]]
}

@test "backup: a failed document create exits 4 without Backup complete" {
  run_backup uploadfails
  [ "$status" -eq 4 ]
  [[ "$output" == *"Local snapshot only"* ]]
  [[ "$output" != *"Backup complete"* ]]
  [[ "$output" != *"op document get"* ]]
}

@test "backup: a successful upload still prints Backup complete and exits 0" {
  run_backup ok
  [ "$status" -eq 0 ]
  [[ "$output" == *"Backup complete"* ]]
  [[ "$output" == *"op document get"* ]]
}
