#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Render the role's swanctl connection from a sample declaration, for CI to load into a real charon.

    render_ipsec_sample.py psk|pubkey|responder|route|hybrid|hybrid-1024 <out.conf>
    render_ipsec_sample.py --proposals hybrid|hybrid-1024|preferred|classical

The second form prints the IKE and ESP proposal lists the role renders, one per line, for the
hybrid CI job's two-gateway negotiation.

Uses test_ipsec.py's sample declarations (documentation addresses, a throwaway key). CI then runs
`swanctl --load-all` with charon up, which parses the file the way a boundary host will.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_ipsec as t  # noqa: E402


SAMPLES = {"psk": (t.PSK_DECL, t.ENV), "pubkey": (t.PUBKEY_DECL, t.ENV), "responder": (t.RESPONDER_DECL, t.RESPONDER_ENV),
           "route": (t.ROUTE_DECL, t.ROUTE_ENV), "hybrid": (t.HYBRID_DECL, t.ROUTE_ENV),
           "hybrid-1024": (t.HYBRID_1024_DECL, t.ENV),
           "preferred": (dict(t.PSK_DECL, hybrid="preferred"), t.ENV), "classical": (t.PSK_DECL, t.ENV)}


def main():
    kind, out = sys.argv[1], sys.argv[2]
    if kind == "--proposals":
        decl, env = SAMPLES[out]
    else:
        decl, env = SAMPLES[kind]
    res = t.ipsec.simple_bn_ipsec(t.declaration(**decl), env)
    if res["errors"]:
        sys.exit("; ".join(res["errors"]))
    if kind == "--proposals":
        print(res["conf"]["ike_proposals"])
        print(res["conf"]["esp_proposals"])
        return
    text = t.Templates().render("swanctl-simple-bn.conf.j2", _sbn_ipsec=res)
    with open(out, "w") as f:
        f.write(text)
    os.chmod(out, 0o600)


if __name__ == "__main__":
    main()
