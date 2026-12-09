"""Refuse a Hydra OAuth2 client id shaped like a UUID.

NetBird keys a user row by the token's subject. A person's subject is their
Kratos identity id, and an OAuth2 client's own token carries its client id, so
a client whose id equals a person's identity id can stand in for that person's
NetBird row. Kratos identity ids and NetBird service-user ids are UUIDs; no
client this repository creates needs one. Every task in ops/ansible that writes
a Hydra client comes after an assert that

    {{ client_id | hydra_client_id_uuid_shaped }}  is false

and ops/ci/check-hydra-client-writers.py fails CI on a write without one. The
one writer that check exempts, trust-sandbox-oidc-client.yml, writes no id
from configuration: it sets skip_consent on a client whose id Hydra generated.

Shaped means 32 hex digits, in any case, with or without the four hyphens of
the 8-4-4-4-12 form, and optional braces or a urn:uuid: prefix.
"""

import re

_UUID = re.compile(
    r"(?:urn:uuid:)?\{?[0-9a-f]{8}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{12}\}?",
    re.IGNORECASE,
)


def hydra_client_id_uuid_shaped(client_id):
    """True when client_id, stripped of surrounding space, has the shape of a UUID."""
    return _UUID.fullmatch(str("" if client_id is None else client_id).strip()) is not None


class FilterModule:
    def filters(self):
        return {"hydra_client_id_uuid_shaped": hydra_client_id_uuid_shaped}
