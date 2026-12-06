#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Loopback endpoints for the cutover tests, answered from world.json:
  https  /health              RustFS health (200 while the rustfs container is healthy)
  http   /metrics             one port per writer container
  http   /api/v1/query        Prometheus `up`, one series per running writer
  http   /api/v1/targets      Prometheus targets: every writer it is set to scrape,
                              running or not, and the MinIO jobs while world.minio_scrape_jobs
  http   /admin/clients/<id>  Hydra admin on the Prometheus port: GET 200 while <id> is in
                              world.hydra_clients, else 404; DELETE removes it (204)
The stand-in host answered for is the one named in the file <pointer>, read on
every request, so one server serves each test host in turn.
usage: server.py <pointer> <cert> <key> <health port> <prom port> <port>=<container> ...
"""
import http.server
import json
import os
import ssl
import sys
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import world as W  # noqa: E402

pointer, cert, key, health_port, prom_port = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), int(sys.argv[5])
writers = dict((int(p), n) for p, n in (a.split("=") for a in sys.argv[6:]))


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, code, body, kind="text/plain"):
        data = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def hydra_client(self, world):
        prefix = "/admin/clients/"
        if self.server.server_address[1] != prom_port or not self.path.startswith(prefix):
            return None
        return self.path[len(prefix):], world.get("hydra_clients") or []

    def do_DELETE(self):
        with open(pointer, encoding="utf-8") as fh:
            os.environ["STUB_WORLD"] = fh.read().strip()
        world = W.load()
        found = self.hydra_client(world)
        if found is None:
            return self.reply(405, "no")
        cid, clients = found
        if cid not in clients:
            return self.reply(404, "not found")
        world["hydra_clients"] = [c for c in clients if c != cid]
        W.save(world)
        return self.reply(204, "")

    def do_GET(self):
        with open(pointer, encoding="utf-8") as fh:
            os.environ["STUB_WORLD"] = fh.read().strip()
        world = W.load()
        port = self.server.server_address[1]
        found = self.hydra_client(world)
        if found is not None:
            return self.reply(200 if found[0] in found[1] else 404, "{}", "application/json")
        if port == health_port:
            c = world["containers"].get("rustfs", {})
            return self.reply(200 if c.get("status") == "running" and c.get("health") == "healthy" else 503, "ok")
        if port == prom_port and self.path.startswith("/api/v1/targets"):
            active = [{"labels": {"job": "audit-subscriber", "instance": "%s:9303" % n}, "health": "unknown"}
                      for n in sorted(writers.values()) if world.get("unscraped") != n]
            if world.get("minio_scrape_jobs"):
                active += [{"labels": {"job": j, "instance": "minio.fixture.test:9000"}, "health": "up"} for j in ("minio", "minio-bucket")]
            return self.reply(200, json.dumps({"status": "success", "data": {"activeTargets": active}}), "application/json")
        if port == prom_port:
            result = [{"metric": {"__name__": "up", "job": "audit-subscriber", "instance": "%s:9303" % n}, "value": [0, "1"]}
                      for n, c in world["containers"].items()
                      if c["status"] == "running" and c.get("metrics") and not world.get("unscraped") == n]
            return self.reply(200, json.dumps({"status": "success", "data": {"resultType": "vector", "result": result}}), "application/json")
        c = world["containers"].get(writers.get(port, ""))
        if not c or c["status"] != "running" or not c.get("metrics"):
            return self.reply(503, "down")
        m = c["metrics"]
        return self.reply(200, "goat_audit_batches_uploaded_total %d\ngoat_audit_write_errors_total %d\ngoat_audit_drop_total %d\n"
                          % (m["uploaded"], m["write_errors"], m["drops"]))


def serve(port, tls):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    if tls:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    threading.Thread(target=srv.serve_forever, daemon=True).start()


serve(health_port, True)
serve(prom_port, False)
for p in writers:
    serve(p, False)
print("ready", flush=True)
threading.Event().wait()
