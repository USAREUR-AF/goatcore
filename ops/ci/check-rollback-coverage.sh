#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Universal deploy-rollback coverage (ADR 1060), fail-closed.
#
# Every DEPLOYING ansible role (one whose tasks reference a container-deploy
# primitive) declares a meta-dependency on `rollback-ledger` in its
# meta/main.yml. Phase C migrated every deploying role, so there are no
# exceptions: a new deploying role fails the build until it carries the
# ledger dependency.
#
# Whole-tree (not diff-scoped) so it holds on every PR.
# References: docs/design/universal-deploy-rollback.md.
set -euo pipefail

ROOT="${1:-.}"
ROLES_DIR="$ROOT/ops/ansible/roles"

note() { echo "$*"; }

[ -d "$ROLES_DIR" ] || { echo "FAIL: no roles dir at $ROLES_DIR"; exit 1; }

# The deploying-role universe = (A) ∪ (B):
#   (A) roles whose tasks/ OR handlers/ reference a container-deploy primitive.
#       We scan tasks/+handlers/ (not README/files — mgmt-host-compose-watch
#       documents `docker compose up` in prose but only installs a systemd
#       watcher) and match both single-line `docker compose … up` and the
#       folded/handler forms where `up -d` / `up --…` sits on its own line, the
#       `--force-recreate` CLI flag / `force_recreate` module param, and the
#       docker_compose/docker_container modules. Bare `restart` is excluded.
#       A command given as a YAML list (`argv: [docker, compose, up, ...]`,
#       inline or one word per line) is not a line any pattern sees:
#       rollback-coverage-argv.py reads the task files and adds those roles.
#   (B) roles that already carry an in-repo deploy-history.yml — the strongest
#       human-curated "this role deploys" signal (a 0859-adopted deployer).
#       Unioning (B) guarantees the ratchet never regresses below existing
#       coverage even if a deploy primitive (e.g. systemd-run) escapes (A).
ROLLBACK_DEPLOY_PATTERN='docker compose.*[[:space:]]up([[:space:]]|$)|up[[:space:]]+-d|up[[:space:]]+--|--force-recreate|force_recreate|community\.docker\.docker_compose|docker_compose_v2|docker_container'
deploying_roles() {
  {
    command grep -rlnE "$ROLLBACK_DEPLOY_PATTERN" \
      "$ROLES_DIR"/*/tasks/ "$ROLES_DIR"/*/handlers/ 2>/dev/null \
      | awk -F/ '{for(i=1;i<=NF;i++) if($i=="roles"){print $(i+1); break}}' || true
    python3 "$(dirname "$0")/rollback-coverage-argv.py" "$ROLES_DIR"
    command find "$ROLES_DIR" -name deploy-history.yml \
      | awk -F/ '{for(i=1;i<=NF;i++) if($i=="roles"){print $(i+1); break}}'
  } | sort -u
}

# A role is covered if its meta/main.yml names the rollback-ledger dependency.
is_covered() {
  local meta="$ROLES_DIR/$1/meta/main.yml"
  [ -f "$meta" ] || return 1
  command grep -qE 'role:\s*rollback-ledger|^\s*-\s*rollback-ledger\s*$' "$meta"
}

fail=0
DEPLOYING=()
while IFS= read -r r; do
  DEPLOYING+=("$r")
done < <(deploying_roles)

# Every deploying role covered.
uncovered=()
if (( ${#DEPLOYING[@]} > 0 )); then
  for r in "${DEPLOYING[@]}"; do
    if is_covered "$r"; then continue; fi
    uncovered+=("$r")
  done
fi
if [ "${#uncovered[@]}" -gt 0 ]; then
  note "FAIL: deploying role(s) with no rollback-ledger meta-dependency:"
  for r in "${uncovered[@]}"; do note "  - $r"; done
  note "  Add to roles/<role>/meta/main.yml:"
  note "    dependencies:"
  note "      - role: rollback-ledger"
  note "        vars: { rollback_component: <role>, rollback_artifact_type: image, rollback_ref: \"{{ <role>_image }}\" }"
  note "  See docs/design/universal-deploy-rollback.md."
  fail=1
fi

if [ "$fail" -ne 0 ]; then exit 1; fi

note "ok: rollback coverage — ${#DEPLOYING[@]} deploying roles, ${#DEPLOYING[@]} covered."
