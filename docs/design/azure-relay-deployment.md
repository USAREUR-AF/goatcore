# Relays on Azure

| Field | Value |
|---|---|
| Status | **Built**, opt-in, off by default: the Terraform module `terraform/modules/goat-relay-azure` (validated, five mocked plans), the inventory generator, the Bastion tunnel script, the `relay_cloud=azure` branches of the relay plays and the Azure DNS-01 hook, each tested offline. **Not measured**: nothing has been applied to a real Azure subscription; tunnels through a live Bastion and certificate renewal on a real zone are unproven. wg-cp0 on Azure: **built** as far as the NSG rule (`wg_cp0_enabled`) and the `wg-cp0-server` refusal until `wg_cp0_secret_storage=local_file`; a wg-cp0 key backup outside the relay is not built. |
| Decision | [ADR 1307](../adr/1307-any-cloud-provider-may-serve-any-service-adopted-one-at-a-time-after-goatbuilder-1-0.md) (Accepted; decision 5 amended 2026-12-08): any cloud provider may serve any service, opt-in, one adoption at a time. The Azure relay tier is its own adoption, after Azure DNS for the DNS-01 challenge, the first, is measured on a goatnet (decision 4); under decision 6 it needs no further ADR. |
| Related | `ops/ansible/README.md` (§ Azure relay playbooks, § Azure relays), `terraform/README.md`, [cloud-infrastructure-discipline.md](cloud-infrastructure-discipline.md) |

## What it is

The AWS relay tier stays the default and is unchanged. A goatnet whose cloud must be Azure builds each relay with `goat-relay-azure`, generates its inventory with `ops/ansible/inventory/generate-relays-azure.sh <env> <terraform_dir>`, which sets `relay_cloud=azure` on every host, and runs the same relay plays. Every Azure branch in those plays is guarded on `relay_cloud` or `relay_dns01_provider`, whose defaults (`aws`, `cloudflare`) are the existing path.

| Concern | AWS (default) | Azure (`relay_cloud=azure`) |
|---|---|---|
| Admin access | SSM, `ssm-user`, S3 bucket for transfers | SSH as the admin user through Azure Bastion tunnels on 127.0.0.1 (`ops/scripts/relay-tunnels-azure.sh <env> up\|pin\|down`); each relay's host key pinned in `inventory/<env>-relay-known_hosts` |
| Public IP | EC2 instance metadata | `relay_public_ip` from the inventory (Terraform output) |
| Relay image | GHCR, or the S3 archive | GHCR only; the archive play ends for an all-Azure inventory |
| DNS-01 | certbot Cloudflare plugin, token from the operator | the Azure DNS-01 path of [acme-dns-providers.md](acme-dns-providers.md) ("Relays"), signed in with the relay VM's managed identity (`relay_dns01_azure_auth=managed_identity`, set by the generator); no DNS secret leaves the operator machine |
| Rathole credentials | written to Secrets Manager | stay on the relay; optional 0600 hand-off file (`-e relay_rathole_handoff_dir=<dir>`) for the site client |
| wg-cp0 private key backup | Secrets Manager | none; the `wg-cp0-server` role refuses until `wg_cp0_secret_storage=local_file` |

## External services the Azure path adds

| Service | Used for | Status |
|---|---|---|
| Azure Virtual Machines, public IP, NSG, optional VNet | the relay itself; the NSG opens the relay's ports, and port 22 only to `ssh_source_prefixes` (the Bastion subnet; empty by default, so no SSH rule) | built (module), not applied |
| Azure Bastion (Standard, tunnelling) | the only admin path to a relay; owned by the Terraform root, not the module | built (scripts), not measured |
| Azure Key Vault | holds the relay's generated SSH private key (`azurerm_key_vault_secret`), read by the inventory generator; owned by the root. No play writes to it | built (module), not applied |
| Managed identity on the relay VM (system-assigned by the module; the hook also accepts a user-assigned one, `relay_dns01_azure_auth=user_assigned_identity` with `relay_dns01_azure_client_id`) | the DNS-01 hook gets an ARM token from the instance metadata endpoint; the root grants it DNS Zone Contributor on the one zone | built (hook, tested offline), not measured |
| Azure DNS | the relay's A record (module) and the `_acme-challenge` TXT record (hook) | built, not measured |

The operator needs `az login`, Reader on each VM, its NIC and the Bastion, and read access to the Key Vault secret. No Entra service principal is created for the relay tier.

## Tests

`terraform -chdir=terraform/modules/goat-relay-azure test` (mocked providers), `ops/ansible/inventory/tests/generate-relays-azure-test.sh`, `ops/ansible/inventory/tests/relay-tunnels-azure-test.sh` (tunnel lifecycle, host-key pinning and refusal of a changed key), `tests/test_azure_dns01_hook.py`.
