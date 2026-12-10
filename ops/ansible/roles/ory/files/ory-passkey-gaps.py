#!/usr/bin/env python3
"""ory-passkey-gaps.py [<kratos admin URL>]: who could not sign in without a password?

Lists every active Kratos identity that holds no passwordless WebAuthn
credential, one `<id> <email>` line each, read through the admin API
(default http://127.0.0.1:4434). The ory role runs it before it lets a goatnet
turn passwords off (ory_kratos_password_enabled: false, ADR 1319 decision 11):
each identity listed would be left with no way to sign in.

A WebAuthn credential registered while WebAuthn was a second factor is not
passwordless (`is_passwordless` false) and does not count.

  exit 0  none
  exit 1  one or more, listed on stdout
  exit 2  the admin API could not be read; nothing was checked
"""
import json
import re
import sys
import urllib.error
import urllib.request

PAGE = 250


def pages(base):
    url = f"{base}/admin/identities?page_size={PAGE}&include_credential=webauthn"
    while url:
        with urllib.request.urlopen(urllib.request.Request(url, headers={"Accept": "application/json"}), timeout=30) as resp:
            yield json.load(resp)
            nxt = re.search(r'<([^>]+)>;\s*rel="next"', resp.headers.get("Link") or "")
            url = (nxt.group(1) if nxt.group(1).startswith("http") else base + nxt.group(1)) if nxt else None


def has_passwordless_passkey(identity):
    webauthn = (identity.get("credentials") or {}).get("webauthn") or {}
    creds = (webauthn.get("config") or {}).get("credentials") or []
    return any(c.get("is_passwordless") for c in creds)


def gaps(identities):
    return [i for i in identities if i.get("state") == "active" and not has_passwordless_passkey(i)]


def main(argv):
    base = (argv[1] if len(argv) > 1 else "http://127.0.0.1:4434").rstrip("/")
    try:
        found = [i for page in pages(base) for i in gaps(page)]
    except (urllib.error.URLError, OSError, ValueError) as err:
        print(f"cannot read identities from {base}: {err}", file=sys.stderr)
        return 2
    for i in found:
        print(i["id"], (i.get("traits") or {}).get("email", ""))
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
