# How the co-located SPIRE agent reaches its server

| Field | Value |
|---|---|
| Status | Built: the agent in the server's network namespace, dialling 127.0.0.1; Compose restarting it with the server; the `goat_container_netns_detached` gauge and the `ContainerNetnsDetached` alert. Measured: the DNS questions each address form asks, and what each kind of server restart does to the agent (below). |
| Scope | The SPIRE agent that runs on the same host as the SPIRE server, from `ops/compose/mgmt-host/docker-compose.spire.yml`. An agent-only host (`spire_agent_only`) runs `docker-compose.spire-agent.yml` and dials the address its configuration names; this document does not change it. |
| Code | `ops/compose/mgmt-host/docker-compose.spire.yml`, `ops/ansible/roles/spire/templates/agent.conf.j2`, `ops/compose/goat-obs/textfile-cron/goat-obs-textfile.sh`, `ops/compose/goat-obs/prometheus/rules/container-health.yml` |
| Tests | `tests/test_spire_agent_dials_server_by_address.py`, `tests/test_goat_obs_textfile_netns.py`, `ops/compose/goat-obs/prometheus/tests/container-netns.test.yml` |

## The rule

The co-located agent asks no DNS question to reach its server. It runs in the server's network namespace (`network_mode: "service:spire-server"`) and its `agent.conf` names the server as `127.0.0.1:8081`.

## Why an address and not the name

SPIRE's agent dials its server through gRPC's DNS resolver. Given a name, that resolver asks for the SRV record `_grpclb._tcp.<name>` on every dial, one more time for each search suffix in the container's `resolv.conf`, and then the address record. Docker's embedded DNS knows the container name `spire-server` but holds no SRV record for it, so it forwards that question to the host's upstream resolver. The name of an internal service then leaves the host on every redial.

Measured with spire-agent 1.11.2, 1.12.4, 1.13.3 and 1.14.0 against a stand-in server, capturing the agent's DNS inside its network namespace:

| `server_address` | DNS questions while redialling |
|---|---|
| `spire-server` | SRV `_grpclb._tcp.spire-server`, the same with each search suffix, then A `spire-server`; every version |
| `spire-server.` | SRV `_grpclb._tcp.spire-server` and A `spire-server`; no search-suffix copies |
| an IP address | none |

No release in that range changes this, so a version bump is not a fix. The server has no fixed address on the `mgmt` network: that network has no `ipam` block, on purpose (`docker-compose.yml`). Sharing the server's network namespace gives the agent an address that never changes: loopback.

## Restarts

The agent stays in the network namespace it joined at start. What a server restart does to it depends on what restarts the server:

| The server is restarted by | The agent | Measured |
|---|---|---|
| Compose (`docker compose restart`, `up -d` that recreates it) | restarted by Compose with it, into the server's new namespace (`depends_on: spire-server: restart: true`) | yes |
| Docker's restart policy (the server process exits; `restart: unless-stopped`) | stays in the old namespace, with loopback only, and cannot reach the server | yes |
| `docker restart spire-server` | the same as the restart policy | yes |

In the two Docker cases the agent keeps serving the SVIDs it holds until they expire and logs `Synchronize failed ... dial tcp 127.0.0.1:8081: connect: connection refused` on every sync. Its own healthcheck (`spire-agent healthcheck`) still passes: SPIRE's agent health check tests only the Workload API socket, not the server. The next `docker compose up -d` that names the agent, a run of the `spire` role, or `docker restart spire-agent` puts it back in the server's namespace.

The signal for those cases is the `ContainerNetnsDetached` alert (warning, after 10 minutes). The root cron `goat-obs-textfile.sh` publishes `goat_container_netns_detached{cid,name,peer}` every 5 minutes for each running container started in another container's network namespace: 1 when its `/proc/<pid>/ns/net` differs from its peer's, 0 when they match. A peer that is not running is left out; the stopped-service alerts cover it. The alert's description names the restart command.

The agent's healthcheck stays, as a check of the Workload API socket that workloads on the host mount.
