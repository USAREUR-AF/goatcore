# Guard bypass switches

Every environment sentinel that disarms a guard or preflight in this repository, in one place. A bypass that a script sets for you is a guard that has been removed without saying so, so each switch below is set by a person, per invocation where the guard allows it.

| Switch | Disarms | Scope | Set where |
|---|---|---|---|
| `GOAT_ALLOW_DESTRUCTIVE_GIT=1` | `.claude/hooks/pretooluse-destructive-git-guard.sh`: hard reset, force-push without lease, forced branch delete, `clean -f`, stash mutations, forced worktree removal | one command | in the command string |
| `GOAT_ALLOW_MASTER_GIT_MUTATE=1` | `.claude/hooks/pretooluse-master-worktree-git-guard.sh`: a mutating git op without `git -C <linked worktree>` | one command | in the command string; the preflight's stale-trunk refusal names it because a master fast-forward is exactly this case |
| `GOAT_ALLOW_DOCKER_DESKTOP=1` | `.claude/hooks/pretooluse-docker-desktop-guard.sh` | one command | in the command string |
| `GOAT_DOCKER_DESKTOP_OK=1` or `~/.goat/state/docker-desktop-allowed` | the same guard | session or machine | environment at launch, or the state file |
| `GOAT_ALLOW_MASTER_WRITE=1` | `.claude/hooks/pretooluse-master-worktree-write-guard.sh`: Edit/Write into the master worktree | session | environment at launch (tool calls carry no per-command env) |
| `GOAT_SKIP_ANSIBLE_PREFLIGHT=1` | `ops/scripts/ansible-preflight.sh` stale-trunk refusal | one run | environment |
| `GOAT_SKIP_ARG_GUARDS=1` | the preflight's zero-task `--tags` and mesh-inventory-collision guards | one run | environment |
| `GOAT_SKIP_GHCR_PARITY=1` | the preflight's registry-namespace parity call | one run | environment |
| `GOAT_ANSIBLE_TRUNK_REMOTE=<name>` | not a bypass: which remote the preflight treats as trunk (default `usareur-af`) | one run | environment |
| `GOAT_CLOSEOUT_PROTOCOL=off` | the default-on close-out skill | session | environment |
| `--no-verify` | both halves of `ops/git-hooks/pre-commit`, including `ops/ci/check-no-live-secret.sh`, the only guard for shapeless live secrets | one commit | CONTRIBUTING forbids it |
| `work release --allow-unmerged "<reason>"` | the merge-check in `ops/work/work release`; the reason is recorded | one release | command line |
| `# docker-bridge-ip-ok: <reason>` as a trailing comment | `ops/ci/check-no-docker-bridge-ip-pins.sh` for that one line only; meant for a network's own ipam gateway, which is a definition rather than a pin; the reason is required and a bare marker is refused (PR #958) | one line | in the artifact, next to the address |

Not overridable by design: `.claude/hooks/pretooluse-agent-reference-guard.sh`.

To put one role's fix onto a goatnet, run the role through `ops/ansible/one-role.yml` instead of writing a play file into the tree and setting `GOAT_SKIP_ANSIBLE_PREFLIGHT=1`. The route needs no switch:

```bash
cd ops/ansible && ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini one-role.yml \
  -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>
```

Run it from `ops/ansible`, naming each inventory with `-i`: a file the tree's commits record, not the ignored local default. Only a role listed in `ops/ansible/one-role-roles.txt` runs this way, with only the extra vars its line lists, given as `-e key=value` with plain values (no quotes, spaces, braces or backslashes). The hosts must be plain group or host names that the named inventories have, reaching at least one host, given on the command line, never `all`, `localhost`, a pattern, a range or an exclusion. The route takes no option that could set extra vars another way, skip part of the role, load code from elsewhere or run a program on the controller (`--tags`, `-M`, `-c`, the SSH argument options, a vault password file or id, and the like). The play, the inventory and `ansible.cfg` must be this tree's, and Ansible's config, inventory, roles, collections, module and plugin paths come from that `ansible.cfg` only: none may be set in the environment. Nor may any other `ANSIBLE_*` setting but the colour ones, any `PYTHON*` setting but the output and bytecode ones, any `LD_*`, `DYLD_*` or `GIT_*` variable, `GOAT_ANSIBLE_TRUNK_REMOTE` or `GOAT_FRESH_SOURCE_TRUNK`. The route pins Ansible's module and plugin paths to the tree, keeps facts in memory only, has Python read bytecode only from a fresh empty folder, and starts `ansible-playbook` with only the environment the tree names: a fixed base (`PATH`, `HOME`, locale, terminal, `SSH_AUTH_SOCK`, proxies), `GOAT_*`, its own settings, and the names the tree's files read, such as the secrets a role reads from the environment. The route refuses `GOAT_SKIP_ANSIBLE_PREFLIGHT=1`.

The route trusts, as every play does: the Python and Ansible on `PATH` and the collections installed for them (`~/.ansible/collections`), the operator's SSH configuration and agent (`~/.ssh/config`, `SSH_AUTH_SOCK`, open ControlMaster connections), and `HOME`. On an offline run (`GOAT_DEPLOY_OFFLINE=1`) it judges the source against the clone's own copy of the trunk, fetched earlier.

The route also needs a reviewed source:

- no uncommitted or untracked file under `ops/`;
- no ignored file under `ops/` that Ansible or a role could read. The local inventory, editor files, the controller's own build output (`ops/scripts/controller-builds.sh`) and a plugin's own bytecode (`__pycache__/<name>.cpython-*.pyc` beside `<name>.py`) pass. Other build output and test caches pass only outside `ops/ansible`, since Ansible searches plugin folders two levels deep;
- no commit off the trunk that changes `ops/`;
- in an assembled tree, an overlay commit on the overlay's main.

Anything else is refused with GB-537. Every other preflight check runs as for any play.

Known hardcoded uses, which the switch's own rule says should not exist: `ops/federation-partnerenv/drill/lib/tunnel.sh:80` and `fabric.sh:119` set `GOAT_SKIP_ANSIBLE_PREFLIGHT=1` for the drill's generated plays, so those runs never see the stale-tree check. Open item in the guard-cull review.
