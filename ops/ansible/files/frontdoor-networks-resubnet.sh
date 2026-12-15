#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# frontdoor-networks-resubnet.sh — give each per-service network the host holds
# the subnet ops/ci/frontdoor-networks.yaml gives it, without stopping anything.
#
# Compose recreates a network whose subnet differs from its compose file only
# when no other container is attached; with the front door or a sidecar on it,
# `docker compose up` fails ("has active endpoints") and leaves the service it
# stopped down. So before any compose up, each such network is recreated in
# place: its members and their aliases are read, the members disconnected, the
# network removed and created again at the list's subnet with the same labels,
# and every member connected back under the same aliases. Compose's config-hash
# label is left off, so Compose takes the new network as its own and does not
# recreate it again.
#
# Arguments: one "name subnet internal" word triple per network of the list.
# A network the host does not hold, or holds at the right subnet, is left alone.
# Prints one "RESUBNET <name> <old> -> <new> [members]" line per network changed.
set -euo pipefail

(( $# % 3 == 0 )) || { echo "usage: $0 name subnet internal [name subnet internal ...]" >&2; exit 2; }

while (( $# )); do
    net="$1" want="$2" internal="$3"
    shift 3
    cur=$(docker network inspect "$net" --format '{{range .IPAM.Config}}{{.Subnet}}{{end}}' 2>/dev/null) || continue
    [[ "$cur" == "$want" ]] && continue

    labels=()
    while IFS= read -r l; do
        [[ -n "$l" ]] && labels+=(--label "$l")
    done < <(docker network inspect "$net" --format \
        '{{range $k, $v := .Labels}}{{if ne $k "com.docker.compose.config-hash"}}{{$k}}={{$v}}{{"\n"}}{{end}}{{end}}')

    read -r -a members <<<"$(docker network inspect "$net" --format '{{range .Containers}}{{.Name}} {{end}}')"
    declare -A aliases=()
    for c in "${members[@]}"; do
        aliases[$c]=$(docker inspect "$c" --format \
            "{{with index .NetworkSettings.Networks \"$net\"}}{{range .Aliases}}{{.}} {{end}}{{end}}")
    done

    for c in "${members[@]}"; do
        docker network disconnect --force "$net" "$c"
    done
    docker network rm "$net" >/dev/null

    args=(--driver bridge --subnet "$want" "${labels[@]}")
    [[ "$internal" == true ]] && args+=(--internal)
    docker network create "${args[@]}" "$net" >/dev/null

    for c in "${members[@]}"; do
        a=()
        for x in ${aliases[$c]}; do
            a+=(--alias "$x")
        done
        docker network connect "${a[@]}" "$net" "$c"
    done
    unset aliases
    echo "RESUBNET $net $cur -> $want [${members[*]}]"
done
