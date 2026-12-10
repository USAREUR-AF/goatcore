# ADR 1278 — A goatnet names its public certificate authority from a reviewed list, with a staging choice and a declared fallback

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-11-29 |
| Repo scope | goat core (`ops/ansible/traefik-acme.yml`, `ops/acme/authorities.yaml`, `ops/validation/`) |
| Supersedes | — |
| Superseded by | — |
| Related | [`pluggable-dependencies.md`](../design/pluggable-dependencies.md) (row 15 and the section on this setting) · ADR 1204 (a declared secrets posture) · ADR 1120 (the release ladder) |

## TL;DR (for a layperson)

A goatnet's public web address needs a certificate from an outside certificate
authority. Until now there was one authority, Let's Encrypt, and no way to
choose another. Let's Encrypt stays the default. This record lets a goatnet
name a different authority from a short list kept in the repository. A test
goatnet that is rebuilt many times can name a staging authority, so its tests
never use up a real weekly allowance. A real goatnet can name a second trusted
authority to switch to when the first one refuses or cannot be reached.

## Context

The management host of an internet goatnet gets its public certificate through
Traefik's ACME client, set up by `ops/ansible/traefik-acme.yml`. The overlay
named no authority, so Traefik used its default. Traefik's reference gives the
`caServer` option as "CA server to use." with the default
`https://acme-v02.api.letsencrypt.org/directory`
(<https://doc.traefik.io/traefik/reference/install-configuration/tls/certificate-resolvers/acme/>,
the pages for Traefik v3.8).

Let's Encrypt limits new certificates for one exact set of names. Its
rate-limit page (<https://letsencrypt.org/docs/rate-limits/>, last updated
August 5, 2026) says:

- "Up to 5 certificates can be issued per exact same set of identifiers every 7 days."
- "The ability to request new certificates for the same exact set of identifiers refills at a rate of 1 certificate every 34 hours."
- "We do not offer overrides for this limit."

A real site asks once and then renews, so it does not meet this limit. A
goatnet that is stood up and torn down repeatedly asks once per stand-up and
meets it on the sixth stand-up in a week. The same page recommends the remedy:
"When testing or troubleshooting your applications, we recommend configuring
your client to use our staging environment, which has significantly higher
limits." The staging page (<https://letsencrypt.org/docs/staging-environment/>)
gives the staging value: "The New Certificates per Exact Set of Identifiers
limit is 30000 per week."

A second need is separate from testing. When the one authority refuses a real
site or cannot be reached, the site has no other source for its certificate.
Traefik's own "Fallback" section covers only certificates it already holds:
"If Let's Encrypt is not reachable, the following certificates will apply",
and "For new (sub)domains which need Let's Encrypt authentication, the default
Traefik certificate will be used until Traefik is restarted." The pages read
describe one `caServer` per certificate resolver, describe a router's
`tls.certResolver` as "The name of the certificate resolver to use"
(<https://doc.traefik.io/traefik/reference/routing-configuration/http/tls/overview/>),
and describe no switch from one resolver to another when issuance fails. A
fallback therefore has to be something the play does.

## Decision

1. **The default is Let's Encrypt production.** A goatnet that declares
   nothing gets it, and its rendered overlay is byte-identical to the one
   before this record (`tests/test_traefik_acme_authority.py` holds the
   rendering of the earlier template as a fixture and compares).

2. **The authority is a declared name from a list in the repository.** A
   goatnet's group vars set `acme_authority: <name>`. The names are the entries
   of `ops/acme/authorities.yaml`; each entry gives the directory URL, whether
   it is a staging authority, whether it needs external account binding, its
   certificate store file and the issuer text the acceptance expects. The first
   pre-task of the play refuses any other name (error GB-448). A directory URL
   is never accepted in group vars or on the command line. Adding an authority
   is a reviewed change to that file. The file holds public names and public
   URLs only; no account of any deployment is named in this repository.

   The list in this change:

   | Name | Directory | Staging | External account binding |
   |---|---|---|---|
   | `letsencrypt` (default) | `https://acme-v02.api.letsencrypt.org/directory` | no | no |
   | `letsencrypt-staging` | `https://acme-staging-v02.api.letsencrypt.org/directory` | yes | no |
   | `google-trust-services` | `https://dv.acme-v02.api.pki.goog/directory` | no | yes |
   | `google-trust-services-staging` | `https://dv.acme-v02.test-api.pki.goog/directory` | yes | yes |

   Each authority has its own store file under `/opt/mgmt-host/letsencrypt/`
   (`acme.json` for the default, `acme-<name>.json` for the others), so a
   change of authority in either direction never mixes two authorities'
   accounts or certificates. The Traefik resolver keeps its one name, `le`: the
   routers and the card proxy refer to it, and the separation is by store file.

3. **External account binding is supplied by reference.** A goatnet that names
   an authority needing it declares `acme_eab_kid` and `acme_eab_hmac` in its
   group vars as `lookup('env', ...)` of variables its secrets posture
   supplies, the way `cloudflare_api_token` is declared. The play refuses
   before it touches Traefik when either is empty (GB-450). The values go to
   `/opt/mgmt-host/.env` (mode 0600) and reach Traefik as the flags
   `--certificatesresolvers.le.acme.eab.kid` and `...eab.hmacencoded` through
   compose interpolation; they are not written into the rendered overlay or
   the play's output. They are flags because the overlay configures Traefik by
   flags, and Traefik's configuration sources are "mutually exclusive (i.e. you
   can use only one at the same time)"
   (<https://doc.traefik.io/traefik/getting-started/configuration-overview/>).
   Traefik expects the HMAC key "in Base64 URL Encoding without padding
   format".

4. **Staging is a named choice, shown, and refused on a production goatnet.**
   No declaration of "this goatnet is production" exists in the tree today.
   The release ladder (`ops/release/ladder.yaml`) names a goatnet per rung, but
   a deployment with one goatnet has no ladder, so the ladder cannot be the
   test. This record adds the smallest declaration: `goatnet_production` in the
   goatnet's group vars, a boolean, **true when unset**. The play refuses a
   staging authority unless the goatnet says `goatnet_production: false`
   (GB-449). Nothing else reads the variable in this change.

   A staging certificate is shown in three places. The play prints a
   `STAGING CERTIFICATE` line when it starts and as its last line. The
   acceptance value set carries `public_certificate_authority` (the name),
   `staging_certificate` and `goatnet_production`. The row
   `enrollment-entrypoint-cert-identity` expects the declared authority's
   issuer text, and the row `relay-cert-system-trust`, which asserts public
   trust of this certificate, reads N/A with `staging_certificate=true`. The
   stand-up plan's phase 7 label is not changed: it is a fixed string in both
   drivers and in the recorded plans.

5. **The fallback is a declared second authority the play switches to once.**
   A goatnet sets `acme_fallback_authority: <name>` from the same list. A
   goatnet that does not set it behaves exactly as today. The fallback must be
   another name on the list, must not be a staging authority unless the
   declared one is, and at most one of the two may need external account
   binding, because a goatnet declares one pair of references (GB-451).
   - The play switches only when a declared name is still served with
     Traefik's default certificate **and** one of two causes is seen. The
     first: the play's wait saw the first authority refuse this name with its
     rate limit (the detection of GB-446, which reads the ACME error
     `urn:ietf:params:acme:error:rateLimited` for this name in the log of the
     Traefik this run created). The play then goes to the switch instead of
     failing with GB-446, and skips the stale-record repair, whose restart
     would place one more order against the same limit. The second: after the
     whole wait and the repair, the management host cannot fetch the first
     authority's directory URL. Any other failure (a DNS token without rights,
     a name that does not resolve) fails the play as today, because a second
     authority would fail the same way.
   - The switch is one step: render the overlay for the fallback authority,
     recreate Traefik once, write the name of the authority in use to
     `/opt/mgmt-host/letsencrypt/authority-in-use`, print one
     `SWITCHED CERTIFICATE AUTHORITY` line naming both authorities and the
     cause, and wait again. There is at most one switch per run and none back.
   - A later run reads that file and starts on the authority in use, with an
     `ON FALLBACK AUTHORITY` line, so a switched goatnet does not go back to
     the first authority, and does not wait out its budget again, on every
     run. A record that names anything other than the declared fallback is
     ignored. Returning is an explicit choice: a run with
     `-e acme_return_to_declared_authority=true`.
   - The acceptance row `public-certificate-authority-in-use` reads that file
     on the management host, names the authority in use, and fails when it is
     neither the declared authority nor the declared fallback. The row
     `enrollment-entrypoint-cert-identity` accepts the fallback's issuer text
     in place of the declared authority's and names the one that matched. The
     value set carries `public_certificate_fallback_authority` (`none` when
     there is none).
   - The card proxy role copies its certificate from the declared authority's
     store. On a goatnet that has moved to its fallback, that copy is not
     moved by this change.

6. **The recommended fallback authority is Google Trust Services**, on the
   facts that could be read (all from
   <https://docs.cloud.google.com/certificate-manager/docs/public-ca>,
   `.../public-ca-tutorial` and `.../quotas`):

   | Point | Google Trust Services (Public CA) |
   |---|---|
   | Directory | production `https://dv.acme-v02.api.pki.goog/directory`; staging `https://dv.acme-v02.test-api.pki.goog/directory` |
   | External account binding | required: "Your ACME client must support external account binding (EAB) to work with Public CA." |
   | How the credential is obtained | a Google Cloud project with the Public CA API enabled, then `gcloud publicca external-account-keys create`; "the `keyId` field contains the EAB key ID, and the `b64MacKey` field contains the EAB HMAC" |
   | Credential lifetime | "You must use an EAB secret within 7 days of obtaining it." "You can only register one ACME account with an EAB secret." "The ACME account registered by using an EAB secret has no expiration." |
   | Limits | per Google Cloud project: "Request a certificate (`newOrder`)" 100 per hour. No limit per exact set of names is stated on the pages read. |
   | Wildcards and challenges | DNS, HTTP and TLS-ALPN challenges; a wildcard needs the DNS challenge: "you cannot validate `*.myorg.example.com` using the non-DNS challenges" |
   | Cost | "There is no charge for requesting certificates from Public CA" |
   | Trust | "publicly trusted TLS certificates that are already in the root of trust stores used by" major browsers, operating systems and applications |
   | Who may use it | "If you are a Google Cloud customer, you can request TLS certificates for your domains directly from Public CA." |

   It fits the fallback because it is a different organization and a different
   root from the default, it supports the DNS challenge and wildcards that the
   overlay uses, and the account it registers does not expire, so the
   single-use credential is needed once per goatnet, at the first registration.

   Not established: the certificate lifetime is not stated on the pages read.
   The subscriber agreement (<https://pki.goog/GTS-SA.pdf>) could not be read
   as text, so its terms as they bear on government use are not assessed here
   and must be read by the person who accepts them. The issuer text recorded
   for this authority in `ops/acme/authorities.yaml` is the service's name and
   has not been compared with an issued certificate. ZeroSSL was to be
   compared; every page of its documentation and terms that was requested
   (`zerossl.com/documentation/acme/`, `/features/acme/`, `/terms/`,
   `/pricing/`) returned HTTP 403 to the reader, so nothing about it is stated
   here and it is not on the list.

## Alternatives considered

- **A directory URL in group vars.** Rejected: a typo or a copied line points
  a goatnet at an authority nobody reviewed, and the store file, the staging
  rule and the acceptance issuer cannot be derived from a URL.
- **Two values only, production and staging.** The first draft of this change.
  Rejected because it cannot name a second trusted authority, which the
  fallback needs.
- **Production decided from the release ladder's top rung.** Rejected: a
  deployment with one goatnet has no ladder, so its real goatnet would not be
  recognized as production. A default of "production unless declared
  otherwise" fails closed.
- **Two Traefik resolvers at once, one per authority.** Rejected: a router
  names one resolver, so each router would still have to be re-rendered to
  move, and both authorities would be asked for certificates from the start.
- **A retry loop between authorities.** Rejected: a loop spends the second
  authority's allowance while the first is failing for a reason the second
  shares, and leaves no single record of which authority a goatnet uses.

## Consequences

**Positive.** A bench, rehearsal or tutorial goatnet stops spending the weekly
allowance of a real name. A real goatnet can keep a second source for its
public certificate. Which authority signed a goatnet's certificate is visible
in the play and in the acceptance.

**Negative.** A staging certificate is refused by every client that verifies
the public name against public roots. That includes browsers, the acceptance
rows that fetch an HTTPS name of the goatnet with system trust, and the
NetBird clients that enroll against the public name unless they are given the
staging root. This change installs no staging root. A staging goatnet
therefore rehearses the certificate phase; whether it must also enroll peers
and pass the whole acceptance is a further decision. A fallback authority that
needs external account binding adds one credential, obtained before it is
needed, to the goatnet's secrets posture.

## Assessor view (SCA-R)

The decision narrows where a public certificate may come from to a reviewed
list under change control (CM-3, CM-6) and keeps the external account binding
credential out of group vars and rendered files (IA-5, SC-12). Certificates
that are not publicly trusted are confined to goatnets that declare they are
not production, and the acceptance reports them (SC-17, CA-7). A second
authority reduces dependence on one external provider for availability
(CP-2, SA-9). Residual risk: the terms of a second authority are a deployment's
to accept, and are not assessed in this record.

## Trigger conditions for revisit

- A goatnet needs an authority whose directory cannot be public in this
  repository.
- Traefik gains a documented way to move from one authority to another
  without the play.
- A second variable begins to read `goatnet_production`; its meaning then
  needs its own record.
- Let's Encrypt changes the limit quoted above or offers an override for it.
