#!/usr/bin/env python3
"""WebSocket smoke test for `simtel serve` (stdlib only, synthetic data).

    python3 scripts/ws-smoke.py HOST:PORT

Performs the protocol-v1 handshake on /api/v1/stream with the same-origin
Origin header, sends `hello`, and requires welcome -> state -> schema ->
snapshot in that order followed by at least one binary frame whose header
carries protocol version 1 and message type 1 (docs/PROTOCOL-002.md).
"""
import base64
import json
import os
import socket
import struct
import sys
import time


def send_text(s: socket.socket, text: str) -> None:
    data = text.encode()
    mask = os.urandom(4)
    hdr = bytearray([0x81])
    n = len(data)
    if n < 126:
        hdr.append(0x80 | n)
    elif n < 65536:
        hdr.append(0x80 | 126)
        hdr += struct.pack('>H', n)
    else:
        hdr.append(0x80 | 127)
        hdr += struct.pack('>Q', n)
    s.sendall(bytes(hdr) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def recv_exact(s: socket.socket, n: int) -> bytes:
    out = b''
    while len(out) < n:
        chunk = s.recv(n - len(out))
        if not chunk:
            raise RuntimeError('connection closed')
        out += chunk
    return out


def recv_frame(s: socket.socket) -> tuple[int, bytes]:
    b0, b1 = recv_exact(s, 2)
    n = b1 & 0x7F
    if n == 126:
        n = struct.unpack('>H', recv_exact(s, 2))[0]
    elif n == 127:
        n = struct.unpack('>Q', recv_exact(s, 8))[0]
    if b1 & 0x80:
        raise RuntimeError('server frames must not be masked')
    return b0 & 0x0F, recv_exact(s, n)


def main() -> int:
    hostport = sys.argv[1]
    # Optional protocol version to negotiate (default 1: v1 compatibility).
    proto = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    host, port = hostport.rsplit(':', 1)
    s = socket.create_connection((host, int(port)), timeout=10)
    key = base64.b64encode(os.urandom(16)).decode()
    req = (
        f'GET /api/v1/stream HTTP/1.1\r\nHost: {hostport}\r\nOrigin: http://{hostport}\r\n'
        f'Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n'
    )
    s.sendall(req.encode())
    resp = b''
    while b'\r\n\r\n' not in resp:
        resp += s.recv(1)
    if not resp.startswith(b'HTTP/1.1 101'):
        print('ws-smoke: upgrade refused:', resp.split(b'\r\n')[0].decode(errors='replace'))
        return 1
    send_text(s, json.dumps({'type': 'hello', 'protocols': [proto], 'rate_hz': 60, 'channels': None}))
    order = []
    binary = 0
    deadline = time.time() + 15
    while time.time() < deadline and binary < 3:
        op, payload = recv_frame(s)
        if op == 1:
            m = json.loads(payload)
            t = m['type']
            if t == 'welcome' and m.get('protocol') != proto:
                print(f'ws-smoke: negotiated protocol {m.get("protocol")}, expected {proto}')
                return 1
            if t not in ('heartbeat', 'pong', 'notice'):
                order.append(t)
        elif op == 2:
            if not order or order[:4] != ['welcome', 'state', 'schema', 'snapshot']:
                print('ws-smoke: binary frame before schema/snapshot:', order)
                return 1
            if len(payload) < 48 or payload[0] != proto or payload[1] != 1:
                print('ws-smoke: bad frame header')
                return 1
            binary += 1
        elif op == 8:
            print('ws-smoke: closed by server', payload[:2].hex())
            return 1
    if order[:4] != ['welcome', 'state', 'schema', 'snapshot'] or binary < 3:
        print('ws-smoke: incomplete:', order, 'binary frames:', binary)
        return 1
    print(f'ws-smoke: PASS (protocol {proto}: {" -> ".join(order[:4])}, {binary} binary frames)')
    return 0


if __name__ == '__main__':
    sys.exit(main())
