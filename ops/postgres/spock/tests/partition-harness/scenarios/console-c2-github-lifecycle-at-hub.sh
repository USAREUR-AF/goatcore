# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# C6 and C10. A invites for a hub-owned record and B queues a separate
# departure. A cannot see B's cleanup until replication has caught up.
EXPECT=""

github_lifecycle() {
  local site="$1" phase="$2"
  docker run --rm --network "$NET" --user "$(id -u):$(id -g)" \
    -v "$WORK/github-lifecycle.test:/usr/local/bin/github-lifecycle.test:ro" \
    -e TEST_GITHUB_PARTITION_PHASE="$phase" -e TEST_GITHUB_PARTITION_SITE="site_$site" \
    -e TEST_GITHUB_PARTITION_DSN="host=$PFX-$site user=postgres password=$PW dbname=id_console_onboard sslmode=disable" \
    -e TEST_GITHUB_PARTITION_ID="$(cat "$SCRATCH/invite-id")" \
    -e TEST_GITHUB_PARTITION_DEPARTURE="$(cat "$SCRATCH/departure-id")" \
    --entrypoint /usr/local/bin/github-lifecycle.test "$IMAGE" -test.run '^TestGitHubLifecyclePartition$'
}

seed() {
  local console="$REPO/ops/goat-id-console" go_image
  go_image="$(awk '$1 == "FROM" && $3 == "AS" && $4 == "build" { print $2; exit }' "$console/Dockerfile")"
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e CGO_ENABLED=0 -e GOWORK=off \
    -v "$console:/src:ro" -v "$WORK:/out" -w /src "$go_image" \
    go test -c -o /out/github-lifecycle.test ./internal/handlers
  con_admit a "c6-invite-$RUN" "c6-invite-$RUN@example.org" > "$SCRATCH/invite-id"
  con_admit b "c10-cleanup-$RUN" "c10-cleanup-$RUN@example.org" > "$SCRATCH/departure-id"
  runner_cycle a
  runner_cycle b
}

write_a() { github_lifecycle a grant; }

write_b() {
  github_lifecycle b queue-cleanup
  github_lifecycle a check
}

after_heal() {
  github_lifecycle b check
  github_lifecycle a cleanup
}

check() {
  local site invitation departure
  invitation="$(cat "$SCRATCH/invite-id")"
  departure="$(cat "$SCRATCH/departure-id")"
  for site in a b; do
    expect_eq "$site: one invitation and no queued delivery" "$(cdb "$site" "
      SELECT jsonb_array_length(repo_grants::jsonb) || ':' || (repo_grants::jsonb->0->>'state') || ':' || security_advance_pending
      FROM onboard_proposals WHERE id='$invitation';")" "1:invited:"
    expect_eq "$site: the spoke's cleanup verified by the hub" "$(cdb "$site" "
      SELECT offboard_github_status FROM onboard_proposals WHERE id='$departure';")" verified
  done
}
