#!/usr/bin/env python3
"""Checks a node's 443 front (infra/node/Caddyfile) from a client's side; boot-test.sh runs it.

  turn443_probe.py backend                      a stand-in for connect-server on 127.0.0.1:8080:
                                                101 for a WebSocket upgrade on /ws, 200 otherwise
  turn443_probe.py check <addr> <port> <sni> <ca.pem> <turn secret>

`check` connects to <addr>:<port> with TLS, SNI <sni>, verifying the certificate against <ca.pem>
for that name, and needs every one of:
  - TURN: an Allocate with a TURN REST credential minted as services/connect/src/turn.ts mints it
    succeeds (XOR-RELAYED-ADDRESS), and one under another secret is refused (401);
  - TURN with ALPN "stun.turn" offered (RFC 7443) also allocates;
  - HTTPS: GET / answers Caddy's 404;
  - WSS: an upgrade on /ws reaches the backend (101), with http/1.1 negotiated for a client that
    offers h2 and http/1.1.
(ACME TLS-ALPN-01 through the front is proved by boot-test.sh with a real issuance from Pebble.)
Standard library only (Amazon Linux 2023's python3). Never prints a credential.
"""

import base64
import hashlib
import hmac
import os
import socket
import ssl
import struct
import sys
import time

MAGIC = 0x2112A442


def attr(t, v):
    pad = (4 - len(v) % 4) % 4
    return struct.pack("!HH", t, len(v)) + v + b"\0" * pad


def message(mtype, attrs, key=None):
    tid = os.urandom(12)
    body = b"".join(attrs)
    if key is not None:
        # MESSAGE-INTEGRITY covers the header with the length including itself (24 bytes).
        head = struct.pack("!HHI", mtype, len(body) + 24, MAGIC) + tid
        mac = hmac.new(key, head + body, hashlib.sha1).digest()
        body += attr(0x0008, mac)
    return struct.pack("!HHI", mtype, len(body), MAGIC) + tid + body, tid


def read_exact(s, n):
    out = b""
    while len(out) < n:
        chunk = s.recv(n - len(out))
        if not chunk:
            raise RuntimeError(f"connection closed after {len(out)} of {n} bytes")
        out += chunk
    return out


def read_message(s):
    head = read_exact(s, 20)
    mtype, length, magic = struct.unpack("!HHI", head[:8])
    if magic != MAGIC:
        raise RuntimeError(f"not a STUN answer: {head[:8].hex()}")
    body = read_exact(s, length)
    attrs, i = {}, 0
    while i + 4 <= len(body):
        t, ln = struct.unpack("!HH", body[i : i + 4])
        attrs[t] = body[i + 4 : i + 4 + ln]
        i += 4 + ln + (4 - ln % 4) % 4
    return mtype, head[8:20], attrs


def tls(addr, port, sni, ca, alpn=None):
    ctx = ssl.create_default_context(cafile=ca)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    if alpn:
        ctx.set_alpn_protocols(alpn)
    raw = socket.create_connection((addr, port), timeout=10)
    s = ctx.wrap_socket(raw, server_hostname=sni)
    s.settimeout(10)
    return s


# SHA-1 (REST credential, MESSAGE-INTEGRITY) and MD5 (long-term key) below are mandated by the TURN
# REST API draft and RFC 5389/5766; this probe must speak the protocol coturn speaks.
def credential(secret, member):
    username = f"{int(time.time()) + 86400}:{member}"
    cred = base64.b64encode(hmac.new(secret.encode(), username.encode(), hashlib.sha1).digest()).decode()
    return username, cred


def allocate(addr, port, sni, ca, username, password, alpn=None):
    """The Allocate answer class: 'ok' (with a relayed address), 'unauthorized' or 'error <code>'."""
    s = tls(addr, port, sni, ca, alpn)
    try:
        transport = attr(0x0019, bytes([17, 0, 0, 0]))  # REQUESTED-TRANSPORT: UDP
        msg, _ = message(0x0003, [transport])
        s.sendall(msg)
        mtype, _, a = read_message(s)
        if mtype != 0x0113 or 0x0014 not in a or 0x0015 not in a:
            raise RuntimeError(f"first Allocate: expected 401 with realm and nonce, got type {mtype:#06x}")
        realm, nonce = a[0x0014], a[0x0015]
        key = hashlib.md5(username.encode() + b":" + realm + b":" + password.encode()).digest()
        msg, _ = message(0x0003, [transport, attr(0x0006, username.encode()), attr(0x0014, realm), attr(0x0015, nonce)], key)
        s.sendall(msg)
        mtype, _, a = read_message(s)
        if mtype == 0x0103:
            if 0x0016 not in a:
                raise RuntimeError("Allocate success without XOR-RELAYED-ADDRESS")
            return "ok"
        code = a.get(0x0009, b"\0\0\0\0")
        n = code[2] * 100 + code[3]
        return "unauthorized" if n == 401 else f"error {n}"
    finally:
        s.close()


def http(addr, port, sni, ca, request, alpn=None):
    s = tls(addr, port, sni, ca, alpn)
    try:
        s.sendall(request.encode())
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = s.recv(4096)
            if not chunk:
                break
            data += chunk
        return s.selected_alpn_protocol(), data.decode(errors="replace")
    finally:
        s.close()


def check(addr, port, sni, ca, secret):
    port = int(port)
    fails = []

    def expect(what, ok, got=""):
        print(f"{'ok  ' if ok else 'FAIL'} {what}{'' if ok else ': ' + got}")
        if not ok:
            fails.append(what)

    user, cred = credential(secret, "mb_abcdefghijklmnop")
    r = allocate(addr, port, sni, ca, user, cred)
    expect("TURN Allocate over TLS on the front", r == "ok", r)
    _, other = credential("another-nodes-secret", "mb_abcdefghijklmnop")
    r = allocate(addr, port, sni, ca, user, other)
    expect("TURN with another node's credential is refused", r == "unauthorized", r)
    r = allocate(addr, port, sni, ca, user, cred, alpn=["stun.turn"])
    expect("TURN with ALPN stun.turn", r == "ok", r)

    _, head = http(addr, port, sni, ca, f"GET / HTTP/1.1\r\nHost: {sni}\r\nConnection: close\r\n\r\n")
    expect("HTTPS GET / reaches Caddy (404)", head.startswith("HTTP/1.1 404") and "Server: Caddy" in head, head[:80])

    upgrade = (
        f"GET /ws HTTP/1.1\r\nHost: {sni}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        "Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    )
    proto, head = http(addr, port, sni, ca, upgrade, alpn=["h2", "http/1.1"])
    expect("WSS upgrade on /ws reaches the backend (101)", head.startswith("HTTP/1.1 101"), head[:80])
    expect("a browser offering h2 and http/1.1 gets http/1.1", proto == "http/1.1", str(proto))

    if fails:
        sys.exit(f"443 front: {len(fails)} check(s) failed")
    print("443 front ok")


def backend():
    srv = socket.create_server(("127.0.0.1", 8080))
    while True:
        c, _ = srv.accept()
        try:
            c.settimeout(5)
            req = b""
            while b"\r\n\r\n" not in req:
                chunk = c.recv(4096)
                if not chunk:
                    break
                req += chunk
            line = req.split(b"\r\n", 1)[0]
            if line.startswith(b"GET /ws ") and b"upgrade: websocket" in req.lower():
                c.sendall(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                    b"Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n"
                )
            else:
                c.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nbackend")
        except OSError:
            pass
        finally:
            c.close()


if __name__ == "__main__":
    if sys.argv[1:2] == ["backend"]:
        backend()
    elif sys.argv[1:2] == ["check"] and len(sys.argv) == 7:
        check(*sys.argv[2:])
    else:
        sys.exit(__doc__)
