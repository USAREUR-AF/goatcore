#!/usr/bin/env bash
# Relay job template: the peer side of a NetBird load-test run (see
# jobs/stack-job.sh). PEERS_ARGS takes any peers/run.sh option, e.g.
# "--peers 50 --rosenpass on --uplink 2mbit".
set -euo pipefail
GOATCORE_REF=__GOATCORE_REF__
STACK_ADDR=__STACK_ADDR__
PEERS_ADDR=__PEERS_ADDR__
PEERS_ARGS="__PEERS_ARGS__"
src="$RUN_SCRATCH/goatcore"
git init -q "$src" && git -C "$src" remote add origin https://github.com/USAREUR-AF/goatcore.git
git -C "$src" sparse-checkout set ops/netbird-loadtest ops/pins ops/upstream/deps
git -C "$src" fetch -q --depth 1 --filter=blob:none origin "$GOATCORE_REF" && git -C "$src" checkout -q FETCH_HEAD
echo "goatcore $(git -C "$src" rev-parse HEAD)"
# shellcheck disable=SC2086
bash "$src/ops/netbird-loadtest/peers/run.sh" --stack-addr "$STACK_ADDR" --peers-addr "$PEERS_ADDR" --out "$RUN_DIR/peers" $PEERS_ARGS
