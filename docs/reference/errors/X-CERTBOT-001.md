# X-CERTBOT-001: a relay cannot renew its certificate unattended

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-CERTBOT-001` is an error of `certbot` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-CERTBOT-001` or `goatbuilder explain X-CERTBOT-001`.

## What it means

the renewal proof on a relay (`certbot renew --dry-run`, started by relay-server.yml as the unit goat-relay-renewal-proof.service) finished and failed. The relay serves its present certificate until that expires and then stops accepting clients.

## Why it happens

- the DNS provider token in /etc/letsencrypt/cloudflare.ini on the relay is wrong, expired or lacks the DNS edit permission for the zone
- the relay cannot reach the certificate authority or the DNS provider
- a renewal configuration under /etc/letsencrypt/renewal/ names a certificate that can no longer be validated

## What to do

One line per step or alternative:

```text
read /var/lib/goat-relay-renewal-proof/log on the relay (the certbot output of the failed run)
export CLOUDFLARE_API_TOKEN_<SITE> with a valid token, then run relay-server.yml again (a stand-up: --from 7)
```

## Read more

- [`ops/ansible/tasks/relay-renewal-proof-start.yml`](../../../ops/ansible/tasks/relay-renewal-proof-start.yml)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
