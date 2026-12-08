# ADR 1307 — Any cloud provider may serve any service, adopted one provider and one service at a time after goatbuilder 1.0

| Field | Value |
|---|---|
| Status | Accepted — designed: no alternative provider is built; the defaults named below are what goat runs |
| Date | 2026-12-08 |
| Deciders | maintainer |
| Repo scope | goat core |
| Amends | [ADR 0202](0202-three-vps-relay-topology.md) (relays on AWS, managed through SSM, secrets in Secrets Manager), [ADR 0312](0312-dns-two-tier.md) (Cloudflare as the public DNS tier), [ADR 0814](0814-traefik-caddy-two-layer-proxy.md) (Let's Encrypt DNS-01 through the Cloudflare API), [ADR 1140](1140-tls-issuer-of-record-public-ca-vs-sovereign-ca.md) (the issuer table keyed to Cloudflare zones) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 0219](0219-multi-repo-iac-state-separation-coordinated-compliance.md) (the per-provider portability table), [ADR 0220](0220-multi-cloud-multi-substrate-posture.md) (multi-provider transit tier, Proposed), [ADR 1179](1179-cloud-infrastructure-discipline.md) (the bar for a cloud host, whatever its provider), [ADR 1204](1204-declared-secrets-posture-and-zero-saas-quickstart.md) (declared secrets posture), [`../design/pluggable-dependencies.md`](../design/pluggable-dependencies.md), [`../design/goatbuilder-v1-gate.md`](../design/goatbuilder-v1-gate.md) |

## TL;DR (for a layperson)

goat may use any cloud provider for any service it runs or depends on: public DNS, the certificate challenge, relay servers, their secrets and the rest. The providers goat uses today stay the default, so a goatnet that changes nothing keeps working exactly as it does. Another provider is added for one service at a time, each addition with its own tests, and none is added until goatbuilder 1.0 has shipped. An organisation that must run on a particular cloud can then use goat there, without goat taking on every provider's differences at once.

## Context

Four accepted decisions name one provider for a service:

| ADR | Service | Provider it names |
|---|---|---|
| 0202 | relay hosts and their administration | AWS: SSM for access, Secrets Manager per region for credentials |
| 0312 | the public DNS tier | Cloudflare, Terraform-managed, DNSSEC signed |
| 0814 | the edge certificate | Let's Encrypt DNS-01 through the Cloudflare API |
| 1140 | which hostnames take a Let's Encrypt certificate | those whose parent zone is a Cloudflare zone goat holds |

Other records already treat the provider as replaceable. ADR 0219 maps every infrastructure-as-code invariant to AWS, GCP and Azure; ADR 1179 rejects "AWS only" for cloud hosts and states that the provider is no exemption from its bar; ADR 0220 (Proposed) asks for two independent providers in the transit tier. `docs/design/pluggable-dependencies.md` lists Cloudflare DNS-01 (row 15) and the AWS SSM doors (row 17) as external dependencies.

An organisation whose cloud is mandated (Azure, for example) cannot use goat for those four services without departing from the records. Two carried contributions are drafts for that reason: an opt-in Azure relay tier (#2747) and Azure DNS for the management certificate's DNS-01 challenge (#2753).

goatbuilder 1.0 (`docs/design/goatbuilder-v1-gate.md`) is the first release that carries a promise, decided by named tests. Every provider path added before it ships is more surface under that promise.

## Decision

1. **Any provider for any service.** A service goat runs or depends on may use any cloud provider. The providers named in ADRs 0202, 0312, 0814 and 1140 are the defaults, not the only choices. Each of those decisions stands in every other respect: the two DNS tiers, the two-layer proxy, three relays behind round-robin enrollment, and an issuer of record decided by the zone. In ADR 1140's table, "a Cloudflare zone we hold" reads "a public zone we hold at a provider goat supports for DNS-01".

2. **A provider takes on the service's properties with it.** The properties the earlier records require stay requirements of whichever provider serves:

   | Service | Property every provider must meet |
   |---|---|
   | public DNS | DNSSEC signing; only enrollment names are public (ADR 0312) |
   | DNS-01 challenge | a credential scoped to the zone, held under the declared secrets posture (ADR 1204) |
   | relay hosts | no SSH from the internet; administration through the provider's brokered access; credentials per region in a provider secret store (ADR 0202) |
   | any host goatnet users depend on | the ten requirements of ADR 1179 |

3. **The default does not move.** An alternative provider is opt-in, chosen by a declared variable (the drafts use `relay_cloud` and `traefik_acme_dns_provider`). A goatnet that declares nothing renders and runs the default path unchanged.

4. **One provider and one service at a time.** Each adoption adds one provider for one service, in its own pull request, and carries:
   - tests that exercise the new provider's path at the CI tier, and a test that the default path renders unchanged;
   - its design document naming the provider, the credentials it needs, the external services it adds, and its status in the words built, measured, designed and not built;
   - a row in `docs/design/pluggable-dependencies.md`;
   - each new credential named by the deploy preflight (`deploy-secrets-needed.py` and `goatbuilder doctor`).

   The next adoption starts once the previous one is measured on a goatnet, not in CI alone.

5. **After goatbuilder 1.0.** No alternative provider merges until goatbuilder 1.0 is released. #2747 and #2753 stay drafts until then.

6. **When an adoption needs its own ADR.** An adoption that only changes which provider serves a service needs no further ADR; this record covers it. One that also changes trust (a new certificate authority, a new identity provider in the authorization path, or mission data on a new path) needs its own.

## Alternatives considered

- **Keep one provider per service.** Rejected: organisations bring mandated clouds, and the only way for them to use goat would be a fork. ADR 1179 already rejected "AWS only" for hosts for the same reason.
- **Allow any provider now, before goatbuilder 1.0.** Rejected: each provider adds code paths, credentials and external services to the surface the 1.0 tests decide. The value of the alternatives does not depend on landing them first.
- **Build a provider abstraction for every service first, then add providers.** Rejected: it designs an interface before a second implementation exists. A common shape is drawn out of a service once two providers serve it.
- **Require two providers per service (ADR 0220's posture, extended).** Not decided here. This record allows a second provider; it does not require one. ADR 0220 stays Proposed and separate.

## Consequences

**Positive.**
- An organisation with a mandated cloud can run goat there, one service at a time, without a fork.
- Each adoption is small, reviewed and tested on its own, and leaves the default path as it was.
- The properties the earlier records require (DNSSEC, no internet SSH, scoped credentials, the ADR 1179 bar) are stated once as requirements of any provider.

**Negative.**
- Every adopted provider is a path to keep tested for as long as it is supported, and an external service in the dependencies register.
- An organisation that needs several services on a new provider waits for each to be adopted and measured in turn.
- Contributions that arrive before goatbuilder 1.0 wait as drafts and need rebasing when their turn comes.

## Assessor view (SCA-R)

Each adoption is a reviewed configuration change with its own tests (CM-3, CM-4), and each new provider is an external system service named in its design document and in the dependencies register (SA-9). The properties in decision 2 carry SC-20 and SC-21 (DNSSEC on the public tier), AC-17 (no internet SSH to relays; brokered administration) and IA-5 (scoped credentials under the declared secrets posture) to every provider. The default path is unchanged, so an existing authorization boundary is unchanged until a goatnet opts in. A goatnet that opts in records the new provider as an external service in its own package. Residual risk: a provider's brokered access or DNSSEC implementation differs in detail from the default's; the per-adoption tests and the measured-on-a-goatnet step are the compensating control.

## Trigger conditions for revisit

- An adoption changes the default path's rendered output or behaviour.
- A mandated provider cannot meet a property in decision 2 for a service.
- Two or more providers serve the same service and their paths share enough to draw a common interface out of them.
- The number of supported providers for one service outgrows what CI can test on every pull request.
