#!/usr/bin/env python3
"""Minimal zenoh mTLS client for the slot-pool isolation proof.

  iso_client.py sub  <cert> <key> <ca> <endpoint> <seconds> [<keyexpr>]
  iso_client.py pub  <cert> <key> <ca> <endpoint> <keyexpr>...
  iso_client.py declpub <cert> <key> <ca> <endpoint> <keyexpr> <count>

sub: subscribe <keyexpr> (default `**`), print RECV <key> for each sample for <seconds>.
pub: put each <keyexpr> (payload "x"), print PUT <key>.
declpub: declare a publisher on <keyexpr> and put <count> samples through it,
10 per second, print PUT <n> for each.
The router's per-slot ACL decides which puts are admitted; a denied put
is silent at the publisher and simply never reaches the subscriber.
"""
import json
import sys
import time

import zenoh

mode, cert, key, ca, endpoint = sys.argv[1:6]
conf = zenoh.Config.from_json5(json.dumps({
    "mode": "client",
    "connect": {"endpoints": [endpoint]},
    "transport": {"link": {"tls": {
        "root_ca_certificate": ca,
        "connect_certificate": cert,
        "connect_private_key": key,
        "enable_mtls": True,
    }}},
}))

session = zenoh.open(conf)
try:
    if mode == "sub":
        def on_sample(sample):
            print("RECV " + str(sample.key_expr), flush=True)
        session.declare_subscriber(sys.argv[7] if len(sys.argv) > 7 else "**", on_sample)
        print("SUB-READY", flush=True)
        time.sleep(float(sys.argv[6]))
    elif mode == "pub":
        time.sleep(0.5)  # let the session settle
        for ke in sys.argv[6:]:
            session.put(ke, b"x")
            print("PUT " + ke, flush=True)
        time.sleep(1.0)
    elif mode == "declpub":
        ke, count = sys.argv[6], int(sys.argv[7])
        publisher = session.declare_publisher(ke)
        time.sleep(0.5)  # let the subscriber interest settle
        for n in range(count):
            publisher.put(str(n).encode())
            print(f"PUT {n}", flush=True)
            time.sleep(0.1)
        time.sleep(1.0)
    else:
        print("unknown mode", file=sys.stderr)
        sys.exit(2)
finally:
    session.close()
