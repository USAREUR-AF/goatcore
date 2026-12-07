# Relay certificate reload

Status: built for both relays; the goat-relay reload is measured on the image,
not yet on a relay host. A relay serves its TLS certificate on `:33073`, and
NetBird clients refuse a relay whose certificate has expired. certbot renews
the certificate on disk 30 days before it expires. A relay that keeps the old
certificate in memory refuses every client when that old certificate expires,
while its port stays open and every renewal reports success.

## Two relays, two reload paths

| Relay | Play | How a renewal reaches it | Status |
|---|---|---|---|
| NetBird's `netbird-relay` | `ops/ansible/relay-server.yml` | A certbot deploy hook restarts the container; the relay reads its certificate only at start. | Built (#2675) |
| goat-relay | `ops/ansible/goat-relay-deploy.yml` | The hook stages the files and sends SIGHUP; the relay swaps the certificate in place. | Built |

goatbuilder's stand-up runs `relay-server.yml` as phase 7 for every internet
goatnet (`crates/goatbuilder/src/standup.rs`), so the NetBird relay path is the
one new goatnets get. Pointing phase 7 at `goat-relay-deploy.yml` is not built.

## goat-relay: reload on SIGHUP

The rustls `ServerConfig` resolves its certificate through
`goat-relay/src/certreload.rs`, shared by the WebSocket and QUIC listeners. On
SIGHUP the relay reads `cert.pem` and `key.pem` again. It swaps the certificate
only when both parse and the key is the certificate's; otherwise it keeps
serving the current one and logs why. New handshakes get the renewed
certificate. Open sessions keep theirs. A TLS 1.3 client that resumes a session
keeps the certificate its first handshake checked, which is still valid during
the renewal window.

The role mounts the certificate's directory, not the two files. A single-file
bind mount stays on the file it was given, so a renewal written as a new file
never reaches the container. The hook writes each file under a temporary name
and renames it into place, so the relay reads the old file or the new one,
never part of one.

The hook, `/etc/letsencrypt/renewal-hooks/deploy/goat-relay-restage.sh`:

1. refuses a renewal not issued for `relay_dns_name`, or expiring within 7
   days, and exits non-zero, leaving the current certificate staged;
2. stages both files by rename;
3. exits once restaged when the container does not exist yet (first issuance);
4. sends SIGHUP and checks that the relay serves the staged certificate,
   comparing SHA-256 fingerprints on the bind address;
5. restarts the container when the fingerprint still differs, or when the
   container is not running. An image built before the reload runs as PID 1
   with no SIGHUP handler and ignores the signal;
6. exits non-zero when the relay still does not serve the renewal, so certbot
   records the failure.

The deploy runs the installed hook after the relay starts, so a missing hook or
a relay that cannot move onto a renewal fails the deploy. `relay-server.yml`
proves its hook the same way.

Measured on Docker with the image built from this change: with the directory
mounted, a renewal staged by rename and SIGHUP moved the served certificate to
the renewal with no container restart. With the two files mounted, the reload
failed and the relay kept serving the old certificate. Not yet measured on a
relay host after the image ships.

## Watching what is served

The daily relay health check and the relay TLS alerts read the certificate a
relay serves, not the file on disk. See `ops/scripts/relay-fleet-healthcheck.py`
and `ops/compose/goat-obs/prometheus/rules/tls-cert-renewal.yml`.

## Not built

- Logging the reloaded certificate's expiry, serial or fingerprint, and the
  served certificate's expiry on the stats endpoint.
- A test that drives a QUIC handshake through a reload. QUIC uses the same
  `ServerConfig` and resolver as the WebSocket path the tests cover.
