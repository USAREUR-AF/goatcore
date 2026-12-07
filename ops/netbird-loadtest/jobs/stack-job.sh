#!/usr/bin/env bash
# Relay job template: the stack side of a NetBird load-test run. Submit it
# together with jobs/peers-job.sh, both with the same GOATCORE_REF and RUN_ID.
# The submitter fills STACK_ADDR and PEERS_ADDR (the two hosts' private
# addresses) at submit time; they are never committed.
set -euo pipefail
GOATCORE_REF=__GOATCORE_REF__
STACK_ADDR=__STACK_ADDR__
PEERS_ADDR=__PEERS_ADDR__
MAX_S=__MAX_S__
src="$RUN_SCRATCH/goatcore"
git init -q "$src" && git -C "$src" remote add origin https://github.com/USAREUR-AF/goatcore.git
git -C "$src" sparse-checkout set ops/netbird-loadtest ops/pins ops/upstream/deps
git -C "$src" fetch -q --depth 1 --filter=blob:none origin "$GOATCORE_REF" && git -C "$src" checkout -q FETCH_HEAD
echo "goatcore $(git -C "$src" rev-parse HEAD)"
bash "$src/ops/netbird-loadtest/stack/run.sh" --stack-addr "$STACK_ADDR" --peers-addr "$PEERS_ADDR" --out "$RUN_DIR/stack" --max-s "$MAX_S"
