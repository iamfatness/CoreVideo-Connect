"""Fake IMDSv2 and Connect Worker for infra/node/test/boot-test.sh (local only, loopback).

IMDS on 127.0.0.1:8169, Worker on 127.0.0.1:8787. State in the directory given as argv[1]:
  public-ip, private-ip   the addresses IMDS reports (the test changes them between boots)
  bootstrap-status        HTTP status the Worker answers bootstrap with (200 or e.g. 401)
  bootstrap-calls         one line per bootstrap request body received
"""

import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

STATE = sys.argv[1]
CODE = "abcdefghijklmnopqrstuvwxyz"
TOKEN = "fake-imds-token"


def read(name, default=""):
    try:
        with open(os.path.join(STATE, name)) as f:
            return f.read().strip()
    except FileNotFoundError:
        return default


class Imds(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def answer(self, status, body=b""):
        self.send_response(status)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_PUT(self):
        if self.path == "/latest/api/token" and self.headers.get("X-aws-ec2-metadata-token-ttl-seconds"):
            return self.answer(200, TOKEN.encode())
        self.answer(400)

    def do_GET(self):
        if self.headers.get("X-aws-ec2-metadata-token") != TOKEN:
            return self.answer(401)  # IMDSv1 refused, as with HttpTokens=required
        paths = {
            "/latest/user-data": CODE,
            "/latest/meta-data/public-ipv4": read("public-ip"),
            "/latest/meta-data/local-ipv4": read("private-ip"),
        }
        if self.path in paths:
            return self.answer(200, paths[self.path].encode())
        self.answer(404)


class Worker(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("content-length", "0"))
        body = self.rfile.read(n).decode()
        with open(os.path.join(STATE, "bootstrap-calls"), "a") as f:
            f.write(body + "\n")
        status = int(read("bootstrap-status", "200"))
        ok = self.path == "/internal/nodes/bootstrap" and json.loads(body) == {"code": CODE}
        if status == 200 and ok:
            out = json.dumps({
                "node_id": "abcdefghijklmnop",
                "secret": "S" * 43,
                "turn_secret": "T" * 42 + "_",
            }).encode()
        else:
            status = 401 if status == 200 else status
            out = b'{"error":"invalid_code"}'
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


servers = [ThreadingHTTPServer(("127.0.0.1", 8169), Imds), ThreadingHTTPServer(("127.0.0.1", 8787), Worker)]
for s in servers[1:]:
    threading.Thread(target=s.serve_forever, daemon=True).start()
open(os.path.join(STATE, "ready"), "w").close()
servers[0].serve_forever()
